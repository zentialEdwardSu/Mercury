package io.peerconnection.transferdemo

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import android.util.AtomicFile
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.security.DigestInputStream
import java.security.MessageDigest
import java.io.File
import java.io.FileOutputStream
import java.io.IOException

internal data class PendingFile(val id: String, val name: String, val size: Long, val file: File)

/** The permanent outbox uses completed app-private files. A temporary import is never listed. */
internal class PendingFiles(private val context: Context) {
    private val root = File(context.filesDir, "mercury-outbox").apply { mkdirs() }

    private val hashes = context.getSharedPreferences("mercury-outbox-sha256", Context.MODE_PRIVATE)
    private val indexing = Mutex()

    private fun stamp(file: File) = "${file.length()}:${file.lastModified()}:"

    // Only completed, immutable outbox entries are eligible. The wire sender and
    // recipient still independently verify the bytes that actually cross the link.
    private suspend fun hash(item: PendingFile): String = indexing.withLock {
        val file = item.file
        if (!file.isFile || file.length() != item.size) throw DemoFailure(DemoError.IO)
        val stamp = stamp(file)
        val cached = hashes.getString(item.id, null)
        if (cached != null && cached.startsWith(stamp) && cached.length == stamp.length + 64)
            return@withLock cached.substring(stamp.length)
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(STREAM_BYTES)
            while (true) {
                currentCoroutineContext().ensureActive()
                val n = input.read(buffer)
                if (n < 0) break
                digest.update(buffer, 0, n)
            }
        }
        val value = digest.digest().toHex()
        synchronized(this) {
            if (!file.isFile || stamp(file) != stamp) throw DemoFailure(DemoError.IO)
            hashes.edit().putString(item.id, stamp + value).apply()
        }
        value
    }

    suspend fun warmUp() = withContext(Dispatchers.IO) {
        for (item in records()) {
            currentCoroutineContext().ensureActive()
            try { hash(item) } catch (_: IOException) { } catch (_: DemoFailure) { }
        }
    }

    suspend fun stage(item: PendingFile, kindle: Boolean): StagedBook = withContext(Dispatchers.IO) {
        val name = BookFormat.verify(item.file, item.name, kindle)
        StagedBook(BookOffer(DemoProtocol.newId(), name.value, name.kind, item.size, hash(item)), item.file)
    }

    @Synchronized
    fun records(): List<PendingFile> = root.listFiles().orEmpty()
        .filter { it.isDirectory && DemoProtocol.isId(it.name) }
        .sortedBy { it.lastModified() }
        .mapNotNull { dir -> dir.listFiles()?.singleOrNull()?.takeIf { it.isFile }
            ?.let { PendingFile(dir.name, it.name, it.length(), it) } }

    @Synchronized
    fun remove(id: String) {
        if (DemoProtocol.isId(id)) {
            File(root, id).deleteRecursively()
            hashes.edit().remove(id).apply()
        }
    }

    private fun name(uri: Uri): String = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
        ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: "文件"

    suspend fun append(uris: List<Uri>) = withContext(Dispatchers.IO) {
        for (uri in uris) {
            val id = DemoProtocol.newId()
            val safe = BookFormat.name(name(uri), false).value
            val scratch = File(root, "import-$id").apply { mkdir() }
            try {
                val source = context.contentResolver.openInputStream(uri) ?: throw IOException("无法读取 $safe")
                val digest = MessageDigest.getInstance("SHA-256")
                DigestInputStream(source, digest).use { input ->
                    FileOutputStream(File(scratch, safe)).use { out ->
                        input.copyTo(out, STREAM_BYTES)
                        out.fd.sync()
                    }
                }
                synchronized(this@PendingFiles) {
                    val destination = File(root, id)
                    if (!scratch.renameTo(destination)) throw IOException("无法保存 $safe")
                    hashes.edit().putString(id, stamp(File(destination, safe)) + digest.digest().toHex()).apply()
                }
            } finally { scratch.deleteRecursively() }
        }
    }

    /** ShareHub writes its private incoming manifest synchronously on the UI thread. Consume
     * complete items there, using an atomic move instead of loading their bytes into the heap. */
    @Synchronized
    fun importSharehub(): Boolean {
        val inbox = File(context.filesDir, "sharehub")
        val manifest = File(inbox, "manifest.json")
        if (!manifest.isFile) return false
        val values = JSONObject(manifest.readText()).getJSONArray("items")
        if (values.length() == 0) return false
        val remaining = JSONArray()
        val failures = ArrayList<String>()
        for (index in 0 until values.length()) {
            val item = values.getJSONObject(index)
            val kind = item.optString("kind")
            if (kind !in setOf("file", "image")) continue
            try {
                val id = item.getString("id").replace("-", "")
                require(DemoProtocol.isId(id))
                val safe = BookFormat.name(item.getString("name"), false).value
                val fileName = item.getString("file")
                val source = File(inbox, fileName)
                require(source.canonicalFile.parentFile == inbox.canonicalFile)
                val destination = File(root, id).apply { mkdir() }
                val target = File(destination, safe)
                // If the process died after the atomic move but before updating the manifest,
                // the same incoming item is already in the outbox.
                if (!target.isFile && !source.renameTo(target)) throw IOException("无法导入 $safe")
            } catch (failure: Exception) {
                remaining.put(item)
                failures += item.optString("name", "文件")
            }
        }
        val atomic = AtomicFile(manifest)
        val output = atomic.startWrite()
        try {
            output.write(JSONObject().put("items", remaining).toString().toByteArray(Charsets.UTF_8))
            atomic.finishWrite(output)
        } catch (failure: Throwable) { atomic.failWrite(output); throw failure }
        if (failures.isNotEmpty()) throw IOException("无法导入 ${failures.joinToString()}")
        return true
    }
}
