package io.peerconnection.transferdemo

import android.content.ContentValues
import android.content.Context
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper

internal data class TransferRecord(val id: String, val name: String, val size: Long, val peer: String, val direction: String, val time: Long, val result: String, val uri: String?)

internal class TransferHistory(context: Context) : SQLiteOpenHelper(context.applicationContext, "mercury-history.db", null, 2) {
    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL("CREATE TABLE transfers (id TEXT PRIMARY KEY, name TEXT NOT NULL, size INTEGER NOT NULL, peer TEXT NOT NULL, direction TEXT NOT NULL, time INTEGER NOT NULL, result TEXT NOT NULL, uri TEXT)")
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        if (oldVersion < 2) db.execSQL("ALTER TABLE transfers ADD COLUMN uri TEXT")
    }

    fun record(offer: BookOffer, peer: String, sending: Boolean, outcome: BookOutcome?, saved: ReceivedBook? = null) {
        writableDatabase.insertWithOnConflict("transfers", null, ContentValues().apply {
            put("id", offer.id)
            put("name", saved?.displayName ?: offer.name)
            put("size", offer.size)
            put("peer", peer)
            put("direction", if (sending) "发送" else "接收")
            put("time", System.currentTimeMillis())
            put("uri", saved?.uri?.toString())
            put("result", when (outcome?.state) {
                BookState.SAVED -> if (sending) "已发送" else "已接收"
                BookState.CANCELLED -> "已取消"
                BookState.FAILED -> if (outcome.error == DemoError.REJECTED) "已拒绝" else outcome.error?.let(::readable) ?: "失败"
                else -> "保存结果待核实"
            })
        }, SQLiteDatabase.CONFLICT_IGNORE)
    }

    fun records(): List<TransferRecord> = readableDatabase.rawQuery(
        "SELECT id,name,size,peer,direction,time,result,uri FROM transfers ORDER BY time DESC", null
    ).use { c ->
        buildList {
            while (c.moveToNext()) add(TransferRecord(c.getString(0), c.getString(1), c.getLong(2), c.getString(3), c.getString(4), c.getLong(5), c.getString(6), c.getString(7)))
        }
    }

    fun deleted(record: TransferRecord) {
        writableDatabase.update("transfers", ContentValues().apply {
            putNull("uri")
            put("result", "已删除")
        }, "id=? AND uri=?", arrayOf(record.id, requireNotNull(record.uri)))
    }

    fun clear() { writableDatabase.delete("transfers", null, null) }
}
