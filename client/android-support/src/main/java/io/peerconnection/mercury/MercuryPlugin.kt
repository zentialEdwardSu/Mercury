package io.peerconnection.mercury

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.location.LocationManager
import android.net.Uri
import android.net.wifi.WifiManager
import android.net.wifi.p2p.WifiP2pManager
import android.os.Build
import android.os.Looper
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
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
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

    @Volatile private var wifiPanelOpen = false

    override fun onResume(activity: AppCompatActivity) {
        wifiPanelOpen = false
        visibility(true)
    }
    override fun onStop(activity: AppCompatActivity) = visibility(false)

    // The SDK's wireless backend checks these permissions and system location.
    // Wi-Fi Direct needs the radio, but no current SSID or internet connection.
    private suspend fun wifiStatus(checkDirect: Boolean): JSObject {
        fun granted(name: String) = context.checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED
        val state = when (context.getSystemService(WifiManager::class.java)?.wifiState) {
            WifiManager.WIFI_STATE_ENABLED -> "on"
            WifiManager.WIFI_STATE_ENABLING -> "starting"
            WifiManager.WIFI_STATE_DISABLED, WifiManager.WIFI_STATE_DISABLING -> "off"
            else -> "unknown"
        }
        val result = JSObject().put("wifi", state).put("panel", wifiPanelOpen)
            .put("nearby", Build.VERSION.SDK_INT < 33 || granted(Manifest.permission.NEARBY_WIFI_DEVICES))
            .put("fine", granted(Manifest.permission.ACCESS_FINE_LOCATION))
            .put("location", context.getSystemService(LocationManager::class.java)?.isLocationEnabled)
            .put("supported", context.packageManager.hasSystemFeature(PackageManager.FEATURE_WIFI_DIRECT))
        if (checkDirect || state == "on") {
            val manager = context.getSystemService(WifiP2pManager::class.java) ?: return result
            // Some vendor services do not reply. Leave the state unknown in that case.
            try {
                manager.initialize(context, Looper.getMainLooper(), null)?.use { channel ->
                    val enabled = CompletableDeferred<Boolean>()
                    manager.requestP2pState(channel) { enabled.complete(it == WifiP2pManager.WIFI_P2P_STATE_ENABLED) }
                    withTimeoutOrNull(700L) { enabled.await() }?.let { result.put("direct", it) }
                }
            } catch (failure: RuntimeException) {
                result.put("directError", failure.stackTraceToString())
            }
        }
        return result
    }

    private fun openWifiPanel(): JSObject {
        if (context.getSystemService(WifiManager::class.java)?.isWifiEnabled == true) return JSObject()
        try {
            activity.startActivity(Intent(Settings.Panel.ACTION_WIFI))
        } catch (_: ActivityNotFoundException) {
            activity.startActivity(Intent(Settings.ACTION_WIFI_SETTINGS))
        }
        wifiPanelOpen = true
        return JSObject().put("opened", true)
    }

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

    @Command
    fun execute(invoke: Invoke) {
        scope.launch {
            try {
                val args = invoke.getArgs()
                val action = args.getString("action")
                val data = args.getJSObject("data") ?: JSObject()
                invoke.resolve(when (action) {
                    "language" -> context.resolveLanguage(data)
                    "installUpdate" -> installUpdate(activity, data)
                    "wifiStatus" -> wifiStatus(data.optBoolean("checkDirect"))
                    "openWifiPanel" -> withContext(Dispatchers.Main) { openWifiPanel() }
                    "watchDirect" -> withContext(Dispatchers.Main) {
                        DirectWatch.start(context, data.getLong("token"), data.getInt("index"), data.getString("address"))
                        JSObject()
                    }
                    "unwatchDirect" -> withContext(Dispatchers.Main) {
                        DirectWatch.stop(data.getLong("token"))
                        JSObject()
                    }
                    "deviceName" -> JSObject().put("name",
                        Settings.Global.getString(context.contentResolver, "device_name") ?: Build.MODEL)
                    "claimShares" -> withContext(Dispatchers.Main) { claimShares() }
                    "folderPick", "folderDestination", "folderPrepare", "folderCommit", "folderDiscard" ->
                        FolderTransfer.execute(activity, action, data)
                    "receivedAction" -> storage.receivedAction(activity, data)
                    "preferences" -> withContext(Dispatchers.Main) { preferences(data.getString("operation")) }
                    else -> storage.execute(action, data)
                })
            } catch (failure: Exception) { invoke.reject(failure.message ?: "system_failed") }
        }
    }
}
