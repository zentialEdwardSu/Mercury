package io.peerconnection.transferdemo

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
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

    @SuppressLint("WakelockTimeout")
    override fun onCreate() {
        super.onCreate()
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel("mercury-transfer", "Mercury 文件传输", NotificationManager.IMPORTANCE_LOW))
        wakeLock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "$packageName:transfer")
        wakeLock.setReferenceCounted(false)
        scope.launch {
            while (isActive) {
                val working = controller(applicationContext).working()
                if (working && !wakeLock.isHeld) wakeLock.acquire()
                if (!working && wakeLock.isHeld) wakeLock.release()
                delay(1_000)
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        try {
            val tap = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            val notification = Notification.Builder(this, "mercury-transfer")
                .setContentTitle("Mercury")
                .setContentText("与已配对设备保持连接")
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentIntent(tap)
                .setOngoing(true)
                .build()
            startForeground(10, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            controller(applicationContext).allowDiscovery(true)
        } catch (_: RuntimeException) { stopSelf() }
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        controller(applicationContext).allowDiscovery(false)
        scope.cancel()
        if (wakeLock.isHeld) wakeLock.release()
        super.onDestroy()
    }

    companion object {
        private var shared: MercuryController? = null
        @Synchronized
        internal fun controller(context: Context) = shared ?: MercuryController(context.applicationContext).also { shared = it }
    }
}
