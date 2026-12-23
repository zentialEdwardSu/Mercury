package io.peerconnection.transferdemo

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.sqlite.SQLiteDatabase
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import io.peerconnection.android.TransportPermissions
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

internal fun missingPermissions(context: Context) = buildList {
    addAll(TransportPermissions.nearbyRuntimePermissions(context))
    add(Manifest.permission.ACCESS_COARSE_LOCATION)
    if (Build.VERSION.SDK_INT >= 33) add(Manifest.permission.POST_NOTIFICATIONS)
}.distinct().filter { context.checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }

@TauriPlugin
class MercuryPlugin(private val activity: Activity) : Plugin(activity) {
    private val context = activity.applicationContext
    private val storage = MediaStoreDownloads(context)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private external fun visibility(visible: Boolean)

    override fun onResume(activity: AppCompatActivity) = visibility(true)
    override fun onStop(activity: AppCompatActivity) = visibility(false)

    private fun preferences(operation: String): JSObject {
        val missing = missingPermissions(activity)
        when (operation) {
            "grant" -> if (missing.isNotEmpty()) activity.requestPermissions(missing.toTypedArray(), 101)
            "settings" -> activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", activity.packageName, null)))
        }
        return JSObject().put("missing", JSONArray(missing))
    }

    // Serialize the handoff with ShareHub's onNewIntent and load callbacks.
    private fun claimShares(): JSObject {
        val dir = File(context.filesDir, "sharehub")
        val manifest = File(dir, "manifest.json")
        val claim = File(dir, "mercury-import.json")
        if (manifest.isFile && !claim.exists()) check(manifest.renameTo(claim))
        return JSObject()
    }

    // Read-only upgrade bridge. Android owns the legacy preferences and database.
    private fun legacy(): JSObject {
        val settings = context.getSharedPreferences("demo-settings", Context.MODE_PRIVATE)
        val labels = context.getSharedPreferences("mercury-device-names", Context.MODE_PRIVATE)
        val name = settings.getString("device-name", null)
            ?: Settings.Global.getString(context.contentResolver, "device_name") ?: Build.MODEL
        val history = JSONArray()
        val path = context.getDatabasePath("mercury-history.db")
        if (path.isFile) SQLiteDatabase.openDatabase(path.path, null, SQLiteDatabase.OPEN_READONLY).use { db ->
            db.rawQuery("SELECT * FROM transfers ORDER BY time DESC", null).use { rows ->
                while (rows.moveToNext()) {
                    val record = JSONObject()
                    rows.columnNames.forEachIndexed { index, key ->
                        if (!rows.isNull(index)) record.put(key, if (key in listOf("size", "time")) rows.getLong(index) else rows.getString(index))
                    }
                    history.put(record)
                }
            }
        }
        return JSObject().put("name", name).put("settings", JSONObject(settings.all))
            .put("labels", JSONObject(labels.all)).put("history", history)
    }

    @Command
    fun execute(invoke: Invoke) {
        val args = invoke.getArgs()
        val action = args.getString("action")
        val data = args.getJSObject("data") ?: JSObject()
        scope.launch {
            try {
                invoke.resolve(when (action) {
                    "legacy" -> legacy()
                    "claimShares" -> withContext(Dispatchers.Main) { claimShares() }
                    "preferences" -> withContext(Dispatchers.Main) { preferences(data.getString("operation")) }
                    else -> storage.execute(action, data)
                })
            } catch (failure: Exception) { invoke.reject(failure.message ?: "系统操作失败") }
        }
    }
}
