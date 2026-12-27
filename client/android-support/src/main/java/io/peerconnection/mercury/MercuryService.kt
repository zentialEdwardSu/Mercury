package io.peerconnection.mercury

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.SharedPreferences
import android.content.res.Configuration
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.os.PowerManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** Owns a foreground service so authenticated sessions and known-device discovery can live past the activity. */
class MercuryService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private lateinit var wakeLock: PowerManager.WakeLock
    private var notice = 0L

    private val languageListener = SharedPreferences.OnSharedPreferenceChangeListener { _, _ ->
        refreshNotification()
    }

    @SuppressLint("WakelockTimeout")
    override fun onCreate() {
        super.onCreate()
        languageSettings.registerOnSharedPreferenceChangeListener(languageListener)
        wakeLock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "$packageName:transfer")
        wakeLock.setReferenceCounted(false)
        scope.launch {
            while (isActive) {
                val working = working()
                if (working && !wakeLock.isHeld) wakeLock.acquire()
                if (!working && wakeLock.isHeld) wakeLock.release()
                val pending = backgroundNotice()
                if (pending >= 0 && pending != notice) {
                    val refresh = (pending == 1L) != (notice == 1L)
                    notice = pending
                    if (refresh) refreshNotification()
                    runCatching { showPending(pending) }
                }
                delay(1_000)
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        refreshNotification(starting = true)
        return START_NOT_STICKY
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        refreshNotification()
    }

    private fun refreshNotification(starting: Boolean = false) {
        try {
            val manager = getSystemService(NotificationManager::class.java)
            val appName = getString(R.string.app_name)
            val label = uiText("$appName file transfers", "$appName 文件传输")
            manager.createNotificationChannel(NotificationChannel("mercury-transfer", label, NotificationManager.IMPORTANCE_LOW))
            val tap = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            val notification = Notification.Builder(this, "mercury-transfer")
                .setContentTitle(appName)
                .setContentText(if (notice == 1L)
                    uiText("Temporary session active. Tap to return.", "临时会话进行中，点按返回应用。")
                    else uiText("Keeping devices connected", "保持设备连接"))
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentIntent(tap)
                .setOngoing(true)
                .build()
            startForeground(10, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            if (starting) running(true)
        } catch (_: RuntimeException) { stopSelf() }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun showPending(id: Long) {
        val manager = getSystemService(NotificationManager::class.java)
        if (id <= 1L) {
            manager.cancel(11)
            return
        }
        val label = uiText("Transfer requests", "传输请求")
        val channel = "mercury-requests"
        manager.createNotificationChannel(NotificationChannel(channel, label, NotificationManager.IMPORTANCE_DEFAULT))
        val tap = PendingIntent.getActivity(this, 1, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        manager.notify(11, Notification.Builder(this, channel)
            .setContentTitle(getString(R.string.app_name))
            .setContentText(uiText("Open the app to review a request.", "有待确认的请求，点按打开应用。"))
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build())
    }

    override fun onDestroy() {
        languageSettings.unregisterOnSharedPreferenceChangeListener(languageListener)
        running(false)
        getSystemService(NotificationManager::class.java).cancel(11)
        scope.cancel()
        if (wakeLock.isHeld) wakeLock.release()
        super.onDestroy()
    }

    private external fun running(enabled: Boolean)
    private external fun working(): Boolean
    private external fun backgroundNotice(): Long
}
