package io.peerconnection.mercury

import android.app.Activity
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import android.net.Uri
import android.os.SystemClock
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.system.ErrnoException
import android.system.OsConstants
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import app.tauri.plugin.JSObject
import java.io.File
import java.text.Normalizer
import java.util.Locale
import java.util.UUID
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

internal object FolderPaths {
    const val maxItems = 10_000
    private const val maxDepth = 32
    private const val maxSegment = 180
    private val reserved = Regex("""con|prn|aux|nul|conin[$]|conout[$]|(?:com|lpt)[1-9]""", RegexOption.IGNORE_CASE)
    private val forbidden = Regex("""[\\/:*?"<>|\p{Cc}\p{Cf}\u2215\u2044]""")

    fun segment(name: String): String {
        for (part in listOf(name, Normalizer.normalize(name, Normalizer.Form.NFKC))) {
            require(part.isNotEmpty() && part.trim() == part && !part.startsWith('.') && !part.endsWith('.')
                && part.toByteArray().size <= maxSegment && !forbidden.containsMatchIn(part)
                && part.none { it.isWhitespace() && it != ' ' }
                && !reserved.matches(part.substringBefore('.').trimEnd())) { "unsafe_name" }
        }
        return name
    }

    fun parts(relative: String, directory: Boolean): List<String> {
        require(relative.endsWith('/') == directory && relative.toByteArray().size <= 2048) { "unsafe_name" }
        val parts = relative.removeSuffix("/").split('/')
        require(parts.size in (if (directory) 1 else 2)..maxDepth) { "unsafe_name" }
        return parts.map(::segment)
    }

    fun uniqueRoot(requested: String, occupied: Set<String>): String {
        val root = segment(requested)
        if (root.lowercase(Locale.ROOT) !in occupied) return root
        for (index in 1..maxItems) {
            val suffix = " ($index)"
            var prefix = root
            while ((prefix + suffix).toByteArray().size > maxSegment) {
                prefix = prefix.substring(0, prefix.offsetByCodePoints(prefix.length, -1))
            }
            val proposal = prefix.trimEnd() + suffix
            if (proposal.lowercase(Locale.ROOT) !in occupied) return segment(proposal)
        }
        error("io")
    }
}

private fun freshId() = UUID.randomUUID().toString().replace("-", "")

private data class Entry(val uri: Uri, val name: String, val directory: Boolean, val size: Long?)
private val fields = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME,
    Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE)

private fun Cursor.entry(tree: Uri): Entry {
    val id = getString(0) ?: error("io")
    return Entry(DocumentsContract.buildDocumentUriUsingTree(tree, id), getString(1) ?: error("io"),
        getString(2) == Document.MIME_TYPE_DIR, if (isNull(3)) null else getLong(3))
}

private fun ContentResolver.entry(uri: Uri): Entry =
    query(uri, fields, null, null, null)?.use { cursor ->
        require(cursor.moveToFirst()) { "received_missing" }
        cursor.entry(uri).also { require(it.uri == uri && !cursor.moveToNext()) { "file_changed" } }
    } ?: error("io")

private fun ContentResolver.children(parent: Uri, limit: Int = Int.MAX_VALUE): List<Entry> {
    val uri = DocumentsContract.buildChildDocumentsUriUsingTree(parent, DocumentsContract.getDocumentId(parent))
    return query(uri, fields, null, null, null)?.use { cursor ->
        check(!cursor.extras.getBoolean(DocumentsContract.EXTRA_LOADING)) { "io" }
        check(cursor.count in 0..limit) { "too_large" }
        buildList {
            while (cursor.moveToNext()) add(cursor.entry(parent))
        }
    } ?: error("io")
}

private fun rootOf(tree: Uri): Uri =
    DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))

private fun ContentResolver.hasGrant(tree: Uri): Boolean = persistedUriPermissions.any {
    it.uri == tree && it.isReadPermission && it.isWritePermission
}

private fun treeOf(uri: Uri): Uri {
    require(uri.scheme == ContentResolver.SCHEME_CONTENT && DocumentsContract.isTreeUri(uri)) { "received_missing" }
    val tree = DocumentsContract.buildTreeDocumentUri(requireNotNull(uri.authority), DocumentsContract.getTreeDocumentId(uri))
    require(DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getDocumentId(uri)) == uri) { "received_missing" }
    return tree
}

// A persisted tree grant alone must never allow a receipt action on an arbitrary sibling.
private class FolderLedger(context: Context) : SQLiteOpenHelper(context, "received-folders.db", null, 1) {
    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL("CREATE TABLE receipts (uri TEXT PRIMARY KEY NOT NULL)")
        db.execSQL("CREATE TABLE pending (uri TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL)")
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) = error("io")

    fun published(uri: Uri): Boolean =
        readableDatabase.rawQuery("SELECT 1 FROM receipts WHERE uri=?", arrayOf(uri.toString())).use { it.moveToFirst() }

    fun record(entry: Entry) {
        writableDatabase.execSQL("INSERT INTO pending VALUES (?,?)", arrayOf(entry.uri.toString(), entry.name))
    }

    fun forget(uri: Uri) {
        writableDatabase.delete("pending", "uri=?", arrayOf(uri.toString()))
    }

    fun publish(reservation: Uri, published: Uri) {
        val db = writableDatabase
        db.beginTransaction()
        try {
            forget(reservation)
            db.execSQL("INSERT OR REPLACE INTO receipts VALUES (?)", arrayOf(published.toString()))
            db.setTransactionSuccessful()
        } finally {
            db.endTransaction()
        }
    }

    // Only our randomly named temporary files are recoverable after process exit.
    // User directories and renamed documents are never removed here.
    fun recover(resolver: ContentResolver) {
        val stale = readableDatabase.rawQuery("SELECT uri,name FROM pending", null).use { cursor ->
            buildList { while (cursor.moveToNext()) add(Uri.parse(cursor.getString(0)) to cursor.getString(1)) }
        }
        for ((uri, name) in stale) runCatching {
            if (resolver.hasGrant(treeOf(uri))) {
                val doc = resolver.entry(uri)
                if (!doc.directory && doc.name == name && name.matches(Regex("mercury-[0-9a-f]{32}[.]part"))) {
                    check(DocumentsContract.deleteDocument(resolver, uri))
                }
                forget(uri)
            }
        }
    }
}

internal object FolderTransfer {
    private val picker = Mutex()
    private val writes = Mutex()
    private val treeId = Regex("[0-9a-f]{32}")
    private val trees = mutableMapOf<String, Tree>()
    private val reservations = mutableMapOf<Uri, Reservation>()
    private var ledger: FolderLedger? = null

    private class Tree(val parent: Uri, val originalName: String) {
        val folders = mutableMapOf<String, Entry>()
        val items = mutableSetOf<String>()
        var lastUsed = SystemClock.elapsedRealtime()
        var active = 0
    }

    private data class Reservation(val tree: Tree, val relative: String, val parent: Uri,
        val entry: Entry, val name: String, val size: Long)

    @Synchronized
    private fun receipts(context: Context): FolderLedger = ledger ?: FolderLedger(context.applicationContext)
        .also { it.recover(context.contentResolver); ledger = it }

    fun authorized(context: Context, uri: Uri): Boolean = runCatching {
        context.contentResolver.hasGrant(treeOf(uri)) && receipts(context).published(uri)
    }.getOrDefault(false)

    suspend fun execute(activity: Activity, action: String, data: JSObject): JSObject {
        try {
            return when (action) {
                "folderPick" -> {
                    val source = picker.withLock { choose(activity, false) } ?: return JSObject()
                    JSObject().put("path", stage(activity.applicationContext, source).absolutePath)
                }
                "folderDestination" -> picker.withLock {
                    val context = activity.applicationContext
                    if (saved(context) == null) {
                        val tree = choose(activity, true) ?: error("cancelled")
                        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                        context.contentResolver.takePersistableUriPermission(tree, flags)
                        check(context.contentResolver.hasGrant(tree)) { "permission_denied" }
                        check(context.contentResolver.entry(rootOf(tree)).directory) { "io" }
                        check(preferences(context).edit().putString("destination", tree.toString()).commit()) { "io" }
                    }
                    receipts(context)
                    JSObject()
                }
                "folderPrepare" -> writes.withLock { prepare(activity.applicationContext, data) }
                "folderCommit", "folderDiscard" -> writes.withLock {
                    finish(activity.applicationContext, data, action == "folderCommit")
                }
                else -> error("storage_unknown")
            }
        } catch (failure: Exception) {
            if (generateSequence<Throwable>(failure) { it.cause }.any { it is ErrnoException && it.errno == OsConstants.ENOSPC }) {
                throw IllegalStateException("no_space", failure)
            }
            throw failure
        }
    }

    private fun preferences(context: Context) = context.getSharedPreferences("folder-transfer", Context.MODE_PRIVATE)

    private fun saved(context: Context): Uri? = preferences(context).getString("destination", null)
        ?.let(Uri::parse)?.takeIf { context.contentResolver.hasGrant(it) }

    private suspend fun choose(activity: Activity, writable: Boolean): Uri? = withContext(Dispatchers.Main) {
        val owner = activity as ComponentActivity
        check(owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) { "cancelled" }
        val result = CompletableDeferred<Uri?>()
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_DESTROY) result.complete(null)
        }
        val launcher = owner.activityResultRegistry.register("mercury-folder-" + freshId(),
            ActivityResultContracts.StartActivityForResult()) { response ->
            result.complete(response.data?.data.takeIf { response.resultCode == Activity.RESULT_OK })
        }
        owner.lifecycle.addObserver(observer)
        try {
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            if (writable) intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION)
            launcher.launch(intent)
            result.await()?.also {
                require(it.scheme == ContentResolver.SCHEME_CONTENT && DocumentsContract.isTreeUri(it)) { "permission_denied" }
            }
        } finally {
            launcher.unregister()
            owner.lifecycle.removeObserver(observer)
        }
    }

    private suspend fun stage(context: Context, tree: Uri): File {
        val resolver = context.contentResolver
        val root = resolver.entry(rootOf(tree))
        require(root.directory) { "unsafe_name" }
        val dir = File(context.filesDir, "mercury-folders")
        check(dir.isDirectory || dir.mkdir()) { "io" }
        val staging = File(dir, freshId())
        check(staging.mkdir()) { "io" }
        val visited = mutableSetOf<Uri>()
        var count = 0
        suspend fun visit(entry: Entry, parent: File, prefix: String) {
            currentCoroutineContext().ensureActive()
            require(visited.add(entry.uri)) { "unsafe_name" }
            val name = FolderPaths.segment(entry.name)
            val relative = prefix + name + if (entry.directory) "/" else ""
            FolderPaths.parts(relative, entry.directory)
            val dest = File(parent, name)
            require(dest.canonicalFile.parentFile == parent.canonicalFile) { "unsafe_name" }
            if (entry.directory) {
                check(dest.mkdir()) { "unsafe_name" }
                val children = resolver.children(entry.uri, FolderPaths.maxItems - count)
                val names = mutableSetOf<String>()
                if (children.isEmpty()) check(++count <= FolderPaths.maxItems) { "too_large" }
                for (child in children) {
                    require(names.add(Normalizer.normalize(child.name, Normalizer.Form.NFC).lowercase(Locale.ROOT))) { "unsafe_name" }
                    visit(child, dest, relative)
                }
            } else {
                check(++count <= FolderPaths.maxItems) { "too_large" }
                check(dest.createNewFile()) { "unsafe_name" }
                val copied = resolver.openInputStream(entry.uri)?.use { input ->
                    dest.outputStream().use { output -> input.copyTo(output, 65536) }
                } ?: error("io")
                require(entry.size == null || entry.size == copied) { "file_changed" }
            }
        }
        try {
            visit(root, staging, "")
            return File(staging, root.name)
        } catch (failure: Throwable) {
            // The random private directory was created exclusively by this operation.
            staging.deleteRecursively()
            throw failure
        }
    }

    private fun prepare(context: Context, data: JSObject): JSObject {
        val key = data.getString("tree")
        val relative = data.getString("relative")
        val directory = data.getBoolean("directory")
        val size = data.getLong("size")
        require(treeId.matches(key) && size >= 0 && (!directory || size == 0L)) { "unsafe_name" }
        val parts = FolderPaths.parts(relative, directory)
        val resolver = context.contentResolver
        val grant = saved(context) ?: error("permission_denied")
        val now = SystemClock.elapsedRealtime()
        // A single file can take longer than the checkpoint lifetime.
        // The Rust receiver owns the tree key across files in this batch.
        trees.entries.removeAll { (other, tree) -> other != key && tree.active == 0 && now - tree.lastUsed > 300_000 }
        require(key in trees || trees.size < 1024) { "busy" }
        val tree = trees.getOrPut(key) { Tree(rootOf(grant), parts.first()) }
        require(tree.parent == rootOf(grant) && tree.originalName == parts.first()) { "unsafe_name" }
        require(relative !in tree.items && tree.items.size < FolderPaths.maxItems) { "unsafe_name" }
        val journal = receipts(context)
        var parent = tree.parent
        var path = ""
        val ancestors = if (directory) parts else parts.dropLast(1)
        try {
            for ((index, requested) in ancestors.withIndex()) {
                path += "$requested/"
                val existing = tree.folders[path]
                val entry = if (existing != null) {
                    val checked = resolver.entry(existing.uri)
                    require(checked.directory && checked.name == existing.name) { "file_changed" }
                    checked
                } else {
                    val names = resolver.children(parent).mapTo(mutableSetOf()) { it.name.lowercase(Locale.ROOT) }
                    val chosen = if (index == 0) FolderPaths.uniqueRoot(requested, names) else requested
                    require(chosen.lowercase(Locale.ROOT) !in names) { "file_changed" }
                    create(resolver, parent, chosen, true).also { tree.folders[path] = it }
                }
                if (directory && index == parts.lastIndex) {
                    require(existing == null && resolver.children(entry.uri).isEmpty()) { "file_changed" }
                }
                parent = entry.uri
            }
            val entry = if (directory) {
                tree.folders.getValue(path)
            } else {
                require(resolver.children(parent).none { it.name.equals(parts.last(), ignoreCase = true) }) { "file_changed" }
                val temp = create(resolver, parent, "mercury-" + freshId() + ".part", false)
                try {
                    journal.record(temp)
                } catch (failure: Throwable) {
                    removeOwned(resolver, temp)
                    throw failure
                }
                temp
            }
            val name = if (directory) entry.name else parts.last()
            require(entry.uri !in reservations) { "file_changed" }
            reservations[entry.uri] = Reservation(tree, relative, parent, entry, name, size)
            tree.items.add(relative)
            tree.lastUsed = now
            tree.active++
            return JSObject().put("uri", entry.uri.toString()).put("name", name)
        } catch (failure: Throwable) {
            prune(resolver, tree, relative)
            throw failure
        }
    }

    private fun create(resolver: ContentResolver, parent: Uri, name: String, directory: Boolean): Entry {
        val type = if (directory) Document.MIME_TYPE_DIR else "application/octet-stream"
        val uri = DocumentsContract.createDocument(resolver, parent, type, name) ?: error("io")
        require(treeOf(uri) == treeOf(parent) && uri != parent) { "permission_denied" }
        val result = resolver.entry(uri)
        require(result.directory == directory && result.name == name) { "file_changed" }
        return result
    }

    private fun finish(context: Context, data: JSObject, commit: Boolean): JSObject {
        val uri = Uri.parse(data.getString("uri"))
        val reservation = reservations[uri] ?: if (commit) error("received_missing") else return JSObject()
        val (tree, relative, parent, entry, name, size) = reservation
        val resolver = context.contentResolver
        var owned = entry
        var canClean = false
        try {
            require(resolver.hasGrant(treeOf(uri)) && treeOf(uri) == treeOf(tree.parent)) { "permission_denied" }
            canClean = true
            require(name == data.getString("name") && size == data.getLong("size") &&
                entry.directory == data.getBoolean("directory")) { "file_changed" }
            val journal = receipts(context)
            if (!commit) {
                if (!entry.directory) {
                    check(removeOwned(resolver, entry)) { "io" }
                    journal.forget(uri)
                }
                tree.items.remove(relative)
                prune(resolver, tree, relative)
                return JSObject()
            }
            val current = resolver.entry(uri)
            require(current.name == entry.name && current.directory == entry.directory) { "file_changed" }
            if (entry.directory) {
                require(resolver.children(uri).isEmpty()) { "file_changed" }
            } else {
                require(current.size == size && resolver.children(parent).none { it.name.equals(name, ignoreCase = true) }) {
                    "file_changed"
                }
                val renamed = DocumentsContract.renameDocument(resolver, uri, name) ?: error("io")
                require(treeOf(renamed) == treeOf(parent) && renamed != parent) { "permission_denied" }
                owned = entry.copy(uri = renamed, name = name)
                val final = resolver.entry(renamed)
                require(!final.directory && final.name == name && final.size == size) { "file_changed" }
            }
            journal.publish(uri, owned.uri)
            return JSObject().put("uri", owned.uri.toString()).put("name", name)
        } catch (failure: Throwable) {
            tree.items.remove(relative)
            if (canClean) {
                if (commit && !entry.directory) runCatching {
                    if (removeOwned(resolver, owned)) receipts(context).forget(uri)
                }
                prune(resolver, tree, relative)
            }
            throw failure
        } finally {
            reservations.remove(uri)
            tree.active--
            tree.lastUsed = SystemClock.elapsedRealtime()
        }
    }

    // Delete only entries created by this transfer that have kept their names
    // and types. Never recursively remove content inside a selected SAF tree.
    private fun removeOwned(resolver: ContentResolver, entry: Entry): Boolean {
        val current = resolver.entry(entry.uri)
        if (current.directory != entry.directory || current.name != entry.name) return false
        if (entry.directory && resolver.children(entry.uri).isNotEmpty()) return false
        return DocumentsContract.deleteDocument(resolver, entry.uri)
    }

    private fun prune(resolver: ContentResolver, tree: Tree, relative: String) {
        var prefix = relative.substringBeforeLast('/', "") + "/"
        while (prefix != "/" && tree.items.none { it.startsWith(prefix) }) {
            val folder = tree.folders[prefix]
            if (folder != null) {
                if (!runCatching { removeOwned(resolver, folder) }.getOrDefault(false)) break
                tree.folders.remove(prefix)
            }
            prefix = prefix.dropLast(1).substringBeforeLast('/', "") + "/"
        }
    }
}
