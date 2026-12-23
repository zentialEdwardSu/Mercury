package io.peerconnection.transferdemo

import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.StatFs
import android.provider.MediaStore
import android.system.ErrnoException
import android.system.OsConstants
import app.tauri.plugin.JSObject
import java.io.File

/** MediaStore operations that the Tauri filesystem plugin does not expose. */
internal class MediaStoreDownloads(private val context: Context) {
    private val resolver = context.contentResolver
    private val pending = context.getSharedPreferences("own-pending-downloads", Context.MODE_PRIVATE)
    private val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    private val relativePath = "${Environment.DIRECTORY_DOWNLOADS}/Mercury/"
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
                    discardRow(checkedUri(data.getString("uri")))
                    JSObject()
                }
                "mediaRecover" -> {
                    recover()
                    JSObject()
                }
                "mediaDelete" -> {
                    deleteReceived(checkedUri(data.getString("uri")), data.getString("name"), data.getLong("size"))
                    JSObject()
                }
                "mediaInspect" -> {
                    val uri = checkedUri(data.getString("uri"))
                    val row = checkedReceived(uri, data.getString("name"))
                    // Rust compares the actual shared stream length. The indexed size may lag publication.
                    JSObject().put("mimeType", row.mimeType ?: "application/octet-stream")
                }
                else -> error("未知存储操作")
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
        require(id >= 0 && ContentUris.withAppendedId(collection, id) == uri) { "收件文件不可用" }
        return uri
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
            check(pending.edit().putBoolean(uri.toString(), true).commit()) { "io" }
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
        pending.edit().remove(uri.toString()).apply()
    }

    private fun deleteReceived(uri: Uri, name: String, size: Long) {
        require(checkedReceived(uri, name).size == size) { "文件已变更" }
        val match = "_size=? AND is_pending=0 AND _display_name=? AND relative_path=? AND owner_package_name=?"
        val args = arrayOf(size.toString(), name, relativePath, owner)
        check(resolver.delete(uri, match, args) == 1) { "文件已变更或无法删除" }
    }

    private fun checkedReceived(uri: Uri, name: String): Row {
        val row = ownRow(uri)
        require(row != null && !row.isPending && row.name == name) { "文件已移动或更名" }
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

    private fun discardRow(uri: Uri) {
        val cleaned = runCatching {
            val row = ownRow(checkedUri(uri.toString()))
            row == null || !row.isPending || resolver.delete(uri,
                "relative_path=? AND owner_package_name=? AND is_pending=1", arrayOf(relativePath, owner)) == 1
        }.getOrDefault(false)
        if (cleaned) pending.edit().remove(uri.toString()).apply()
    }

    private fun recover() {
        // Clean the pre-Rust private staging names from prior app versions.
        File(context.noBackupFilesDir, "book-staging").listFiles()?.forEach { file ->
            if (file.name.matches(Regex("(send|recv|export)-[0-9]+\\.part")) && file.isFile) file.delete()
        }
        val candidates = pending.all.keys.mapNotNull { runCatching { checkedUri(it) }.getOrNull() }.toMutableSet()
        runCatching {
            val filter = "${MediaStore.Downloads.RELATIVE_PATH}=? AND ${MediaStore.Downloads.OWNER_PACKAGE_NAME}=? AND ${MediaStore.Downloads.IS_PENDING}=1"
            query(collection, arrayOf(MediaStore.Downloads._ID), filter, arrayOf(relativePath, owner))?.use {
                while (it.moveToNext()) candidates += ContentUris.withAppendedId(collection, it.getLong(0))
            }
        }
        for (uri in candidates) discardRow(uri)
    }
}
