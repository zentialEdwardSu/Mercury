package io.peerconnection.mercury

import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.res.AssetFileDescriptor
import java.util.Locale
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.StatFs
import android.provider.MediaStore
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.webkit.MimeTypeMap
import android.system.ErrnoException
import android.system.OsConstants
import app.tauri.plugin.JSObject
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** MediaStore operations that the Tauri filesystem plugin does not expose. */
internal class MediaStoreDownloads(private val context: Context) {
    private val resolver = context.contentResolver
    private val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    private val relativePath = "${Environment.DIRECTORY_DOWNLOADS}/${context.getString(R.string.app_name)}/"
    private val owner = context.packageName

    fun execute(operation: String, data: JSObject): JSObject {
        try {
            return when (operation) {
                "mediaCheckSpace" -> {
                    checkSpace(data.getLong("size"))
                    JSObject()
                }
                "mediaReserve" -> reserve(data.getString("name"), data.getString("mimeType"))
                "mediaCommit" -> {
                    commit(checkedUri(data.getString("uri")), data.getString("name"))
                    JSObject()
                }
                "mediaDiscard" -> {
                    check(discardRow(checkedUri(data.getString("uri")))) { "io" }
                    JSObject()
                }
                "mediaRecover" -> {
                    recover()
                    JSObject()
                }
                "mediaDelete" -> {
                    val uri = Uri.parse(data.getString("uri"))
                    if (DocumentsContract.isTreeUri(uri)) {
                        checkedDocument(uri, data.getString("name"), data.getLong("size"))
                        check(DocumentsContract.deleteDocument(resolver, uri)) { "file_changed_delete_failed" }
                    } else {
                        deleteReceived(checkedUri(uri.toString()), data.getString("name"), data.getLong("size"))
                    }
                    JSObject()
                }
                "mediaExists" -> {
                    val uri = Uri.parse(data.getString("uri"))
                    if (DocumentsContract.isTreeUri(uri)) {
                        require(FolderTransfer.authorized(context, uri)) { "received_missing" }
                        val exists = resolver.query(uri, arrayOf(Document.COLUMN_DOCUMENT_ID), null, null, null)
                            ?.use { it.moveToFirst() } ?: error("io")
                        return JSObject().put("exists", exists)
                    }
                    checkedUri(uri.toString())
                    val exists = query(uri, arrayOf(MediaStore.Downloads._ID), null, null)
                        ?.use { it.moveToFirst() } ?: error("io")
                    JSObject().put("exists", exists)
                }
                "mediaInspect" -> {
                    val file = receipt(data)
                    require(file.mime != Document.MIME_TYPE_DIR) { "unsupported_file" }
                    JSObject().put("mimeType", file.mime)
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

    private fun checkedUri(raw: String): Uri {
        val uri = Uri.parse(raw)
        val id = ContentUris.parseId(uri)
        require(id >= 0 && ContentUris.withAppendedId(collection, id) == uri) { "received_missing" }
        return uri
    }

    private data class Receipt(val uri: Uri, val name: String, val size: Long, val mime: String)

    private fun checkedDocument(uri: Uri, name: String, size: Long, directoryAllowed: Boolean = false): String {
        require(uri.scheme == "content" && DocumentsContract.isDocumentUri(context, uri)
            && FolderTransfer.authorized(context, uri)) { "received_missing" }
        val documentId = DocumentsContract.getDocumentId(uri)
        require(DocumentsContract.buildDocumentUriUsingTree(uri, documentId) == uri) { "received_missing" }
        val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_SIZE, Document.COLUMN_MIME_TYPE)
        return resolver.query(uri, columns, null, null, null)?.use {
            require(it.moveToFirst() && it.getString(0) == documentId && it.getString(1) == name) { "file_renamed" }
            if (it.getString(3) == Document.MIME_TYPE_DIR) {
                require(directoryAllowed && size == 0L) { "file_changed" }
            } else require(!it.isNull(2) && it.getLong(2) == size) { "file_changed" }
            it.getString(3)
        } ?: error("received_missing")
    }

    private fun receipt(data: JSObject): Receipt {
        val uri = Uri.parse(data.getString("uri"))
        val name = data.getString("name")
        val size = data.getLong("size")
        val row = if (DocumentsContract.isTreeUri(uri)) null else checkedReceived(checkedUri(uri.toString()), name)
        val mime = if (row == null) checkedDocument(uri, name, size, data.optBoolean("directory")) else row.mimeType
        if (mime == Document.MIME_TYPE_DIR) {
            require(row == null && data.optBoolean("directory")) { "file_changed" }
            return Receipt(uri, name, size, mime)
        }
        // The Downloads index may lag publication. Check the descriptor itself.
        resolver.openAssetFileDescriptor(uri, "r")?.use {
            val length = it.length
            if (length == AssetFileDescriptor.UNKNOWN_LENGTH) {
                // SAF size was verified by checkedDocument. For Downloads use its owned row.
                require(row == null || row.size == size) { "file_changed" }
            } else require(length == size) { "file_changed" }
        } ?: error("received_missing")
        val inferred = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
        return Receipt(uri, name, size, inferred ?: mime ?: "application/octet-stream")
    }

    // Mirror desktop/received.rs. Never hand an arbitrary provider MIME to ACTION_VIEW.
    private val openTypes = mapOf(
        "txt" to "text/plain", "pdf" to "application/pdf", "md" to "text/markdown", "csv" to "text/csv",
        "rtf" to "application/rtf", "doc" to "application/msword", "xls" to "application/vnd.ms-excel",
        "ppt" to "application/vnd.ms-powerpoint",
        "docx" to "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" to "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" to "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" to "application/vnd.oasis.opendocument.text", "ods" to "application/vnd.oasis.opendocument.spreadsheet",
        "odp" to "application/vnd.oasis.opendocument.presentation", "epub" to "application/epub+zip",
        "azw3" to "application/vnd.amazon.ebook", "mobi" to "application/x-mobipocket-ebook",
        "png" to "image/png", "jpg" to "image/jpeg", "jpeg" to "image/jpeg", "bmp" to "image/bmp",
        "gif" to "image/gif", "webp" to "image/webp", "tiff" to "image/tiff", "heic" to "image/heic",
        "avif" to "image/avif", "mp3" to "audio/mpeg", "mp4" to "video/mp4", "avi" to "video/x-msvideo",
        "flac" to "audio/flac", "mpg" to "video/mpeg", "mkv" to "video/x-matroska", "aac" to "audio/aac",
        "wav" to "audio/wav", "mov" to "video/quicktime", "webm" to "video/webm", "m4a" to "audio/mp4",
        "ogg" to "audio/ogg", "zip" to "application/zip", "7z" to "application/x-7z-compressed",
        "rar" to "application/vnd.rar", "tar" to "application/x-tar", "gz" to "application/gzip"
    )

    private fun containingFolder(uri: Uri): Uri {
        if (DocumentsContract.isTreeUri(uri)) {
            val ids = DocumentsContract.findDocumentPath(resolver, uri)?.path ?: error("folder_moved")
            require(ids.size >= 2 && ids.first() == DocumentsContract.getTreeDocumentId(uri)
                && ids.last() == DocumentsContract.getDocumentId(uri)) { "folder_moved" }
            return DocumentsContract.buildDocumentUriUsingTree(uri, ids[ids.lastIndex - 1])
        }
        return DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:" + relativePath.trimEnd('/'))
    }

    private fun clip(file: Receipt): ClipData {
        require(file.mime != Document.MIME_TYPE_DIR) { "unsupported_file" }
        return when (file.name.substringAfterLast('.', "").lowercase()) {
            "txt" -> {
                // Leave room for transaction overhead in the binder buffer.
                require(file.size in 0..256L * 1024) { "too_large" }
                val bytes = resolver.openInputStream(file.uri)?.use { input ->
                    val data = ByteArray(file.size.toInt())
                    java.io.DataInputStream(input).readFully(data)
                    require(input.read() == -1) { "file_changed" }
                    data
                } ?: error("received_missing")
                val text = bytes.decodeToString(throwOnInvalidSequence = true)
                require('\u0000' !in text) { "unsupported_file" }
                ClipData.newPlainText(file.name, text)
            }
            "png", "jpeg", "jpg", "webp", "bmp", "gif" -> {
                val options = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
                resolver.openInputStream(file.uri)?.use { android.graphics.BitmapFactory.decodeStream(it, null, options) }
                require(options.outWidth > 0 && options.outHeight > 0 && options.outMimeType != null) { "unreadable_received" }
                ClipData(file.name, arrayOf(options.outMimeType), ClipData.Item(file.uri))
            }
            else -> error("unsupported_file")
        }
    }

    suspend fun receivedAction(activity: Activity, data: JSObject): JSObject {
        val file = receipt(data)
        when (data.getString("operation")) {
            "copyReceived" -> {
                val content = clip(file)
                withContext(Dispatchers.Main) {
                    activity.getSystemService(ClipboardManager::class.java).setPrimaryClip(content)
                }
            }
            "openFolder", "openReceived" -> {
                val directory = data.getString("operation") == "openFolder"
                val intent = Intent(Intent.ACTION_VIEW).apply {
                    if (directory) setDataAndType(containingFolder(file.uri), Document.MIME_TYPE_DIR)
                    else {
                        val type = if (file.mime == Document.MIME_TYPE_DIR) Document.MIME_TYPE_DIR
                            else openTypes[file.name.substringAfterLast('.', "").lowercase(Locale.ROOT)] ?: error("unsupported_file")
                        setDataAndType(file.uri, type)
                    }
                    if (!directory || DocumentsContract.isTreeUri(file.uri)) addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                }
                withContext(Dispatchers.Main) {
                    try { activity.startActivity(intent) }
                    catch (_: android.content.ActivityNotFoundException) { error("open_failed") }
                }
            }
            else -> error("request_invalid")
        }
        return JSObject()
    }

    private fun checkSpace(size: Long) {
        val reserve = 8L * 1024 * 1024
        check(size in 0..Long.MAX_VALUE - reserve) { "no_space" }
        val free = context.getExternalFilesDir(null)?.let { runCatching { StatFs(it.path).availableBytes }.getOrNull() }
        check(free == null || free >= size + reserve) { "no_space" }
    }

    private fun reserve(name: String, mimeType: String): JSObject {
        val uri = resolver.insert(collection, ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, name)
            put(MediaStore.Downloads.MIME_TYPE, mimeType)
            put(MediaStore.Downloads.RELATIVE_PATH, relativePath)
            put(MediaStore.Downloads.IS_PENDING, 1)
        }) ?: error("io")
        try {
            checkedUri(uri.toString())
            val row = ownRow(uri)?.takeIf { it.isPending } ?: error("io")
            return JSObject().put("uri", uri.toString()).put("name", row.name)
        } catch (failure: Exception) {
            discardRow(uri)
            throw failure
        }
    }

    private fun commit(uri: Uri, name: String) {
        // Rust has copied, synced and independently verified the pending row.
        check(ownRow(uri)?.let { it.isPending && it.name == name } == true) { "io" }
        val change = resolver.update(uri, ContentValues().apply {
            put(MediaStore.Downloads.IS_PENDING, 0)
        }, "_display_name=? AND relative_path=? AND owner_package_name=? AND is_pending=1", arrayOf(name, relativePath, owner))
        check(change == 1) { "io" }
    }

    private fun deleteReceived(uri: Uri, name: String, size: Long) {
        require(checkedReceived(uri, name).size == size) { "file_changed" }
        val match = "_size=? AND is_pending=0 AND _display_name=? AND relative_path=? AND owner_package_name=?"
        val args = arrayOf(size.toString(), name, relativePath, owner)
        check(resolver.delete(uri, match, args) == 1) { "file_changed_delete_failed" }
    }

    private fun checkedReceived(uri: Uri, name: String): Row {
        val row = ownRow(uri)
        require(row != null && !row.isPending && row.name == name) { "file_renamed" }
        return row
    }

    private data class Row(val name: String, val size: Long?, val mimeType: String?, val isPending: Boolean)

    private fun ownRow(uri: Uri): Row? {
        val fields = arrayOf(
            MediaStore.Downloads.DISPLAY_NAME, MediaStore.Downloads.SIZE, MediaStore.Downloads.MIME_TYPE,
            MediaStore.Downloads.IS_PENDING, MediaStore.Downloads.RELATIVE_PATH, MediaStore.Downloads.OWNER_PACKAGE_NAME
        )
        return query(uri, fields, null, null)?.use { cursor ->
            if (cursor.moveToFirst() && cursor.getString(4) == relativePath && cursor.getString(5) == owner) {
                Row(cursor.getString(0), if (cursor.isNull(1)) null else cursor.getLong(1), cursor.getString(2), cursor.getInt(3) == 1)
            } else null
        }
    }

    private fun query(uri: Uri, fields: Array<String>, filter: String?, args: Array<String>?): Cursor? {
        return if (Build.VERSION.SDK_INT >= 30) {
            resolver.query(uri, fields, Bundle().apply {
                if (filter != null) {
                    putString(ContentResolver.QUERY_ARG_SQL_SELECTION, filter)
                    putStringArray(ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, args)
                }
                putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
            }, null)
        } else {
            @Suppress("DEPRECATION")
            resolver.query(MediaStore.setIncludePending(uri), fields, filter, args, null)
        }
    }

    private fun discardRow(uri: Uri): Boolean = runCatching {
            val row = ownRow(checkedUri(uri.toString()))
            row == null || !row.isPending || resolver.delete(uri,
                "relative_path=? AND owner_package_name=? AND is_pending=1", arrayOf(relativePath, owner)) == 1
        }.getOrDefault(false)

    private fun recover() {
        // Also cover a process death between MediaStore.insert and SQLite.
        val candidates = mutableSetOf<Uri>()
        runCatching {
            val filter = "${MediaStore.Downloads.RELATIVE_PATH}=? AND ${MediaStore.Downloads.OWNER_PACKAGE_NAME}=? AND ${MediaStore.Downloads.IS_PENDING}=1"
            query(collection, arrayOf(MediaStore.Downloads._ID), filter, arrayOf(relativePath, owner))?.use {
                while (it.moveToNext()) candidates += ContentUris.withAppendedId(collection, it.getLong(0))
            }
        }
        for (uri in candidates) discardRow(uri)
    }
}
