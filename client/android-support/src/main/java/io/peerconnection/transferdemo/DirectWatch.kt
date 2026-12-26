package io.peerconnection.transferdemo

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.wifi.p2p.WifiP2pGroup
import android.net.wifi.p2p.WifiP2pManager
import android.os.Looper
import androidx.core.content.ContextCompat
import java.net.NetworkInterface

/** All callbacks, including teardown, are serialized on the main looper. */
internal class DirectWatch private constructor(
    private val app: Context,
    private val token: Long,
    private val index: Int,
    private val address: String,
) : BroadcastReceiver() {
    private val manager = app.getSystemService(WifiP2pManager::class.java)
    private var channel: WifiP2pManager.Channel? = null
    private var registered = false
    private var request = 0L
    private var groupName: String? = null
    private var hadClient = false
    private external fun lost(token: Long)

    companion object {
        private var current: DirectWatch? = null
        private var retired = 0L

        fun start(app: Context, token: Long, index: Int, address: String) {
            if (token <= retired || token <= (current?.token ?: 0)) return
            current?.close()
            val watch = DirectWatch(app, token, index, address)
            current = watch
            try {
                watch.open()
            } catch (_: RuntimeException) {
                stop(token)
            }
        }

        fun stop(token: Long) {
            retired = maxOf(retired, token)
            current?.takeIf { it.token == token }?.close()
        }
    }

    private fun open() {
        channel = manager?.initialize(app, Looper.getMainLooper()) { close() }
        if (channel == null) return close()
        val filter = IntentFilter().apply {
            addAction(WifiP2pManager.WIFI_P2P_CONNECTION_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_PEERS_CHANGED_ACTION)
            addAction(WifiP2pManager.WIFI_P2P_STATE_CHANGED_ACTION)
        }
        // System Wi-Fi may use a privileged UID. The broadcast is only a hint,
        // never evidence of a lost link. Always query our own group.
        ContextCompat.registerReceiver(app, this, filter, ContextCompat.RECEIVER_EXPORTED)
        registered = true
        refresh()
    }

    override fun onReceive(context: Context, intent: Intent) = refresh()

    @SuppressLint("MissingPermission")
    private fun refresh() {
        val live = channel ?: return
        val seq = ++request
        try {
            manager?.requestGroupInfo(live) { group ->
                if (current === this && seq == request) inspect(group)
            }
        } catch (_: RuntimeException) {
            close()
        }
    }

    private fun inspect(group: WifiP2pGroup?) {
        val iface = try {
            NetworkInterface.getByIndex(index)
        } catch (_: Exception) {
            return
        }
        val bound = iface != null && iface.inetAddresses.toList().any { it.hostAddress == address }
        val matches = bound && group != null && group.`interface` == iface?.name
        if (matches && (groupName == null || group.networkName == groupName)) {
            val clients = group.clientList.size
            groupName = group.networkName
            if (!group.isGroupOwner || clients > 0 || !hadClient) {
                if (group.isGroupOwner && clients > 0) hadClient = true
                return
            }
        } else if (bound && (groupName == null || group == null)) {
            // A null group callback alone can mean the service is unavailable.
            return
        }
        lost(token)
        close()
    }

    private fun close() {
        if (current === this) current = null
        if (registered) {
            registered = false
            runCatching { app.unregisterReceiver(this) }
        }
        val previous = channel
        channel = null
        runCatching { previous?.close() }
    }
}
