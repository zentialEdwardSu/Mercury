package io.peerconnection.transferdemo

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.webkit.WebView
import androidx.activity.result.ActivityResult
import androidx.appcompat.app.AppCompatActivity
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

@TauriPlugin
class MercuryPlugin(private val activity: Activity) : Plugin(activity) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val model get() = MercuryService.controller(activity.applicationContext)

    override fun load(webView: WebView) {
        super.load(webView)
        activity.runOnUiThread { runCatching { model.files.importSharehub() } }
    }

    override fun onNewIntent(intent: Intent) {
        // Run after all plugins, including ShareHub, have accepted the incoming intent.
        android.os.Handler(android.os.Looper.getMainLooper()).post { runCatching { model.files.importSharehub() } }
    }

    override fun onResume(activity: AppCompatActivity) { model.foreground(true) }
    override fun onStop(activity: AppCompatActivity) { model.foreground(false) }

    private fun preferences(operation: String): JSObject {
        val missing = DemoPermissions.missingAppPermissions(activity)
        when (operation) {
            "status" -> Unit
            "grant" -> if (missing.isNotEmpty()) activity.requestPermissions(missing.toTypedArray(), 101)
            "settings" -> activity.startActivity(Intent(
                android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                Uri.fromParts("package", activity.packageName, null)
            ))
            else -> error("未知设置")
        }
        val groups = missing.map {
            when (it) {
                android.Manifest.permission.POST_NOTIFICATIONS -> "通知"
                android.Manifest.permission.ACCESS_FINE_LOCATION, android.Manifest.permission.ACCESS_COARSE_LOCATION -> "位置"
                "android.permission.ACCESS_LOCAL_NETWORK" -> "本地网络"
                else -> "附近设备"
            }
        }.distinct()
        return JSObject().put("missing", org.json.JSONArray(groups))
    }

    @Command
    fun execute(invoke: Invoke) {
        val args = invoke.getArgs()
        val action = args.getString("action")
        val data = args.getJSObject("data") ?: JSObject()
        scope.launch {
            try {
                if (action == "preferences") {
                    invoke.resolve(preferences(data.getString("operation")))
                } else if (action == "pick") {
                    val picker = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                        addCategory(Intent.CATEGORY_OPENABLE)
                        type = "*/*"
                        putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    }
                    startActivityForResult(invoke, picker, "pickResult")
                } else if (action == "prepareShare") invoke.resolve(model.prepareShare(data.getString("id")))
                else invoke.resolve(model.action(action, data))
            } catch (failure: Exception) { invoke.reject(failure.message ?: "操作失败") }
        }
    }

    @ActivityCallback
    private fun pickResult(invoke: Invoke, result: ActivityResult) {
        scope.launch {
            try {
                if (result.resultCode == Activity.RESULT_OK) {
                    val data = result.data
                    val uris = LinkedHashSet<Uri>()
                    data?.data?.let { uris.add(it) }
                    data?.clipData?.let { clip -> for (index in 0 until clip.itemCount) clip.getItemAt(index).uri?.let { uris.add(it) } }
                    model.files.append(uris.toList())
                }
                invoke.resolve(model.snapshot())
            } catch (failure: Exception) { invoke.reject(failure.message ?: "文件导入失败") }
        }
    }
}
