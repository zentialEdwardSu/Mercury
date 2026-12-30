package io.peerconnection.mercury

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.Settings
import androidx.core.content.FileProvider
import app.tauri.plugin.JSObject
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

// Called on the plugin's IO dispatcher after Rust has rechecked the digest.
// Only hand over a read grant for this exact file in the private cache.
@Suppress("DEPRECATION")
internal suspend fun installUpdate(activity: Activity, data: JSObject): JSObject {
    require(activity is MainActivity && activity.packageName == "io.peerconnection.mercury")
    val name = data.getString("fileName")
    require(Regex("""mercury-update-[a-zA-Z0-9_-]+\.apk""").matches(name))
    // Android may alias the profile directory. Resolve the trusted parent
    // first, then reject any link at the downloaded file itself.
    val apk = File(File(activity.cacheDir.canonicalFile, "updates"), name)
    require(apk.canonicalFile == apk && apk.isFile)
    val pm = activity.packageManager
    val flags = PackageManager.GET_SIGNING_CERTIFICATES
    val current = pm.getPackageInfo(activity.packageName, flags)
    val candidate = requireNotNull(pm.getPackageArchiveInfo(apk.path, flags))
    require(candidate.packageName == activity.packageName)
    require(candidate.versionName == data.getString("version"))
    require(candidate.longVersionCode > current.longVersionCode)
    val signers = current.signingInfo?.apkContentsSigners?.toSet()
    if (signers.isNullOrEmpty() || signers != candidate.signingInfo?.apkContentsSigners?.toSet()) {
        return JSObject().put("result", "signature")
    }
    return withContext(Dispatchers.Main) {
        check(!activity.isFinishing && !activity.isDestroyed)
        if (!pm.canRequestPackageInstalls()) {
            activity.startActivity(Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.fromParts("package", activity.packageName, null)))
            JSObject().put("result", "permission")
        } else {
            val uri = FileProvider.getUriForFile(activity, activity.packageName + ".fileprovider", apk)
            val request = Intent(Intent.ACTION_INSTALL_PACKAGE)
                .setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                .putExtra(Intent.EXTRA_RETURN_RESULT, true)
            JSObject().put("result", if (activity.launchInstaller(request)) "opened" else "busy")
        }
    }
}
