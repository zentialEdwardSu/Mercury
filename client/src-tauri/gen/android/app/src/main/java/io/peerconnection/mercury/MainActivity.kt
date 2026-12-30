package io.peerconnection.mercury

import android.os.Bundle
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.lifecycle.Lifecycle

class MainActivity : TauriActivity() {
  private var requested = false
  private external fun shareReady()
  private external fun installerActive(active: Boolean): Boolean
  private val installer = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
    installerActive(false)
  }

  internal fun launchInstaller(intent: Intent): Boolean {
    if (lifecycle.currentState != Lifecycle.State.RESUMED || !installerActive(true)) return false
    try {
      installer.launch(intent)
      return true
    } catch (failure: RuntimeException) {
      installerActive(false)
      throw failure
    }
  }

  override fun onDestroy() {
    // A foreground service may survive task removal without an activity result.
    if (isFinishing) installerActive(false)
    super.onDestroy()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    normalizeShare(intent)
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  override fun onNewIntent(intent: Intent) {
    normalizeShare(intent)
    try {
      super.onNewIntent(intent)
      if (intent.action == Intent.ACTION_SEND || intent.action == Intent.ACTION_SEND_MULTIPLE) shareReady()
    }
    catch (_: SecurityException) { Toast.makeText(this, uiText("The sharing app did not grant read access.", "分享源未授权读取文件"), Toast.LENGTH_SHORT).show() }
  }

  @Suppress("DEPRECATION")
  private fun normalizeShare(intent: Intent) {
    if (intent.action !in setOf(Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE)) return
    val streams = LinkedHashSet<Uri>()
    if (intent.action == Intent.ACTION_SEND) (intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri)?.let { streams.add(it) }
    else intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)?.let { streams.addAll(it) }
    intent.clipData?.let { clip -> for (index in 0 until clip.itemCount) clip.getItemAt(index).uri?.let { streams.add(it) } }
    intent.clipData = null
    val readable = streams.filter { uri ->
      runCatching {
        require(uri.scheme == "content" && uri.authority?.substringAfterLast('@') != "$packageName.fileprovider")
        // ShareHub uses the reported extension for its private staging file.
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
          val column = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
          if (column >= 0 && cursor.moveToFirst()) cursor.getString(column)?.let { name ->
            require('/' !in name && '\\' !in name && name.substringAfterLast('.', "").toByteArray().size <= 218)
          }
        }
        contentResolver.openAssetFileDescriptor(uri, "r")?.use { true } ?: false
      }.getOrDefault(false)
    }
    if (readable.size != streams.size) Toast.makeText(this, uiText("Some files cannot be read. Check the sharing app’s permissions.", "部分分享文件无法读取，请检查来源应用的分享权限"), Toast.LENGTH_SHORT).show()
    intent.removeExtra(Intent.EXTRA_STREAM)
    if (readable.isNotEmpty()) when (intent.action) {
      Intent.ACTION_SEND -> intent.putExtra(Intent.EXTRA_STREAM, readable.first())
      Intent.ACTION_SEND_MULTIPLE -> intent.putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(readable))
    }
  }

  override fun onResume() {
    super.onResume()
    val missing = missingPermissions(this)
    if (missing.isNotEmpty() && !requested) {
      requested = true
      requestPermissions(missing.toTypedArray(), 101)
    }
    startMercury()
  }

  override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<String>, grantResults: IntArray) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == 101) startMercury()
  }

  private fun startMercury() {
    runCatching { startForegroundService(Intent(this, MercuryService::class.java)) }
  }
}
