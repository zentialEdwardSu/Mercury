package io.peerconnection.transferdemo

import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import app.tauri.plugin.JSObject
import io.peerconnection.android.AndroidDiscoveryOptions
import io.peerconnection.android.AndroidNearbyDevice
import io.peerconnection.android.AndroidNearbyEvent
import io.peerconnection.android.AndroidNearbyId
import io.peerconnection.android.AndroidNearbyPairing
import io.peerconnection.android.AndroidPeer
import io.peerconnection.android.AndroidPeerSdk
import io.peerconnection.android.AndroidWifiRole
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import java.io.File

internal class MercuryController(private val app: Context) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val restartLock = Mutex()
    private val settings = app.getSharedPreferences("demo-settings", Context.MODE_PRIVATE)
    private val labels = app.getSharedPreferences("mercury-device-names", Context.MODE_PRIVATE)
    private val identity = File(app.noBackupFilesDir, "peer-demo-v1")
    private val storage = BookStorage(app)
    val history = TransferHistory(app)
    val files = PendingFiles(app)
    private val recovery = scope.launch { storage.recover() }
    init { scope.launch { files.warmUp() } }
    private var sdk: AndroidPeerSdk? = null
    private var session: DemoSession? = null
    private var network: Job? = null
    private var selectedId: AndroidNearbyId? = null
    private val seenAt = mutableMapOf<String, Long>()
    private var waitingFor: String? = null
    private var stage = ""
    private fun recent(id: String) = seenAt[id]?.let { SystemClock.elapsedRealtime() - it < 9_000 } == true
    private var selectionDeadline = 0L
    private var connectedId: String? = null
    private var connectedName: String? = null
    private var wantSend = false
    private var visible = false
    private var enabled = false
    private var connecting = false
    private var generation = 0L
    private var paired = emptySet<String>()
    private var rows = LinkedHashMap<AndroidNearbyId, AndroidNearbyDevice>()
    private var prompt: JSObject? = null
    private var answer: CompletableDeferred<String>? = null
    private var error: String? = null
    private var lastNotice: String? = null
    private var lastSessionWorking = false

    init { scope.launch { loadPairs() } }

    private fun fallbackName(): String = cleanName(Settings.Global.getString(app.contentResolver, "device_name") ?: Build.MODEL)
    private fun cleanName(name: String): String {
        val output = StringBuilder()
        for (codePoint in name.trim().codePoints().toArray()) {
            if (BookFormat.invisibleNameCodePoint(codePoint)) continue
            val next = String(Character.toChars(codePoint))
            if ((output.toString() + next).toByteArray(Charsets.UTF_8).size > 48) break
            output.append(next)
        }
        return output.toString().ifBlank { "Android" }
    }
    private fun localName() = settings.getString("device-name", null) ?: fallbackName()
    private fun knownName(id: String) = labels.getString(id, null) ?: "设备 ${id.take(8).uppercase()}"
    private fun peerId(device: AndroidNearbyDevice) = device.possiblePeerId?.toHex()
    private fun rowId(device: AndroidNearbyDevice) = peerId(device) ?: "nearby:${device.id.round}:${device.id.row}"
    private fun label(device: AndroidNearbyDevice) = device.displayName?.takeIf { it.isNotBlank() }
        ?: peerId(device)?.takeIf { it in paired }?.let(::knownName) ?: "附近设备"
    private fun auto(id: String) = settings.getBoolean("auto-receive:$id", false)
    private fun remember(id: String, name: String) {
        val known = labels.getString(id, null)
        if (known != name && !(known?.startsWith(name) == true && name.toByteArray().size >= 10))
            labels.edit().putString(id, name).apply()
    }

    fun allowDiscovery(value: Boolean) {
        enabled = value
        if (value) scope.launch { restartLock.withLock { start() } }
        if (!value) stop()
    }

    fun foreground(value: Boolean) {
        if (visible == value) return
        visible = value
        // System Wi-Fi confirmation may pause the Activity during a handoff.
        if (!value && !connecting) answer?.complete("no")
        if (!value && connecting && prompt != null) { answer?.complete("no"); restart() }
        else if (!connecting && session == null && enabled) restart()
        if (!value) {
            session?.ui?.value?.let { ui ->
                ui.batchPrompt?.let { session?.approve(it.id, false) }
                ui.file?.takeIf { it.phase == FilePhase.ASKING }?.let { session?.approve(it.id, false) }
            }
        }
    }

    private fun start() {
        if (!enabled || network != null) return
        val token = ++generation
        network = scope.launch { discover(token) }
    }

    fun restart() = scope.launch {
        restartLock.withLock {
            stopAndJoin()
            start()
        }
    }

    fun stop() = scope.launch { restartLock.withLock { stopAndJoin() } }

    private suspend fun stopAndJoin() {
        ++generation
        answer?.complete("no")
        network?.cancelAndJoin()
        network = null
        waitingFor = null
        selectedId = null
        wantSend = false
        connecting = false
        rows.clear()
    }

    private suspend fun loadPairs() {
        if (sdk != null) return
        runCatching {
            restartLock.withLock {
                if (sdk == null && network?.isActive != true) {
                    val handle = AndroidPeerSdk.open(app, directory = identity)
                    try { paired = handle.pairedPeers().map { it.peerId.toHex() }.toSet() }
                    finally { withContext(Dispatchers.IO + NonCancellable) { handle.close() } }
                }
            }
        }
    }

    private suspend fun ask(kind: String, message: String, code: String? = null): String? {
        if (!visible || answer != null) return null
        val response = CompletableDeferred<String>()
        val previousCode = prompt?.takeIf { it.getString("kind") == "code" }
        answer = response
        prompt = JSObject().put("id", DemoProtocol.newId()).put("kind", kind).put("message", message).put("code", code)
        return try { withTimeoutOrNull(60_000) { response.await() } }
        finally { answer = null; prompt = previousCode }
    }

    private suspend fun enterPin(): ByteArray? {
        Log.d("Mercury", "Pairing invitation input requested")
        return ask("pin", "输入对方设备显示的六位配对码")
            ?.takeIf { it.length == 6 && it.all { char -> char in '0'..'9' } }?.toByteArray(Charsets.US_ASCII)
    }

    private suspend fun showPin(code: ByteArray): Boolean {
        if (!visible) return false
        Log.d("Mercury", "Pairing invitation display requested")
        val id = DemoProtocol.newId()
        prompt = JSObject().put("id", id).put("kind", "code").put("message", "请在对方设备输入此配对码")
            .put("code", String(code, Charsets.US_ASCII))
        return true
    }

    private suspend fun discover(token: Long) {
        recovery.join()
        var owner: AndroidPeerSdk? = null
        var attemptedConnection = false
        try {
            while (scope.isActive && enabled && token == generation) {
                if (!visible && paired.isEmpty()) { rows.clear(); delay(2_000); continue }
                val lan = DemoPermissions.lanAddress(app)
                val direct = DemoPermissions.mayHostGroup(app)
                if (lan == null && !direct) { rows.clear(); delay(2_000); continue }
                val roles = if (direct) setOf(AndroidWifiRole.GROUP_OWNER, AndroidWifiRole.GROUP_CLIENT) else emptySet()
                val handle = AndroidPeerSdk.open(app, directory = identity, verifiedWifiRoles = roles, consent = {
                    stage = "正在建立直连"
                    ask("confirm", "需要允许系统调整无线连接以传输文件") == "yes"
                })
                owner = handle; sdk = handle
                paired = handle.pairedPeers().map { it.peerId.toHex() }.toSet()
                val scan = handle.startNearbyDiscovery(AndroidDiscoveryOptions(ble = DemoPermissions.canBle(app), udp = lan != null), lan,
                    if (visible) AndroidNearbyPairing(::enterPin, ::showPin) else null,
                    deviceName = localName(), foreground = visible)
                if (error == "附近设备发现暂不可用，请刷新重试") error = null
                attemptedConnection = false
                try {
                    rows.clear()
                    val until = SystemClock.elapsedRealtime() + 110_000
                    while (token == generation && SystemClock.elapsedRealtime() < until) {
                        when (val event = scan.nextEvent(250)) {
                            is AndroidNearbyEvent.Upsert -> {
                                val device = event.device
                                if (rows[device.id]?.hasBle != device.hasBle || rows[device.id]?.hasLan != device.hasLan)
                                    Log.d("Mercury", "Discovery LAN=${device.hasLan} BLE=${device.hasBle} incoming=${device.incoming}")
                                rows[device.id] = device
                                peerId(device)?.takeIf { it in paired }?.let { seenAt[it] = SystemClock.elapsedRealtime() }
                                peerId(device)?.takeIf { it in paired }?.let { id -> device.displayName?.let { remember(id, it) } }
                            }
                            is AndroidNearbyEvent.Removed -> rows.remove(event.id)
                            is AndroidNearbyEvent.Merged -> {
                                if (selectedId == event.from) selectedId = event.into
                                rows.remove(event.from)
                            }
                            null -> Unit
                        }
                        waitingFor?.let { id ->
                            val found = rows.values.firstOrNull { peerId(it) == id }
                            if (found != null) { selectedId = found.id; waitingFor = null }
                            else if (SystemClock.elapsedRealtime() >= selectionDeadline) {
                                waitingFor = null; wantSend = false; error = "设备已离线"
                            }
                        }
                        if (waitingFor != null) continue
                        val localSelection = selectedId != null
                        var next = selectedId?.let(rows::get)
                        if (localSelection && next == null) {
                            if (SystemClock.elapsedRealtime() >= selectionDeadline) {
                                selectedId = null
                                wantSend = false
                                error = "设备已离线，请刷新后重试"
                            }
                            continue
                        }
                        if (next == null) {
                            next = rows.values.firstOrNull { it.incoming && (visible || peerId(it) in paired) }
                            if (next != null && peerId(next) !in paired && ask("confirm", "${label(next)} 请求配对，是否继续？") != "yes") {
                                rows.remove(next.id); next = null
                            }
                        }
                        if (next != null) {
                            val outgoing = localSelection && wantSend
                            selectedId = null; wantSend = false; connecting = true
                            attemptedConnection = true
                            val name = label(next)
                            peerId(next)?.takeIf { it in paired }?.let { seenAt[it] = SystemClock.elapsedRealtime() }
                            stage = "正在连接"
                            Log.d("Mercury", "Connect LAN=${next.hasLan} BLE=${next.hasBle}")
                            val started = SystemClock.elapsedRealtime()
                            val peer = scan.connect(next)
                            Log.d("Mercury", "Connected in ${SystemClock.elapsedRealtime() - started} ms")
                            stage = "正在验证设备"
                            prompt = null
                            rows.clear()
                            runSession(peer, name, outgoing, localSelection, handle)
                            break
                        }
                    }
                } finally {
                    withContext(Dispatchers.IO + NonCancellable) {
                        runCatching { scan.close() }.onFailure { Log.w("Mercury", "Discovery cleanup stopped (${it.javaClass.simpleName})") }
                    }
                    if (selectedId != null) {
                        selectedId = null; wantSend = false
                        error = "设备发现已更新，请重新选择"
                    }
                    session = null; connecting = false; prompt = null; rows.clear()
                    connectedId = null; connectedName = null
                    withContext(Dispatchers.IO + NonCancellable) {
                        runCatching { handle.close() }.onFailure { Log.w("Mercury", "SDK cleanup stopped (${it.javaClass.simpleName})") }
                    }
                    owner = null; sdk = null
                }
                delay(350)
            }
        } catch (stopped: CancellationException) { throw stopped }
        catch (failure: Exception) {
            Log.w("Mercury", "Nearby operation stopped (${failure.javaClass.simpleName}, ${failure.stackTrace.firstOrNull()?.methodName}, ${failure.message?.takeIf { it.matches(Regex("[a-zA-Z :()_-]{1,80}")) }})")
            // Cleanup or a subsequent scan failure must not replace a completed transfer's
            // explicit rejection/cancellation message.
            val rotating = !attemptedConnection && (failure is java.net.SocketTimeoutException || failure.message == "security: pin store already open")
            if (!rotating && error == null) error = if (attemptedConnection) "连接未完成，请重试" else "附近设备发现暂不可用，请刷新重试"
        }
        finally {
            connecting = false; prompt = null; session = null; connectedId = null; connectedName = null
            withContext(Dispatchers.IO + NonCancellable) {
                runCatching { owner?.close() }.onFailure { Log.w("Mercury", "SDK cleanup stopped (${it.javaClass.simpleName})") }
            }
            sdk = null
            if (token == generation && enabled) {
                scope.launch {
                    delay(if (attemptedConnection) 180 else 650)
                    restartLock.withLock {
                        if (token == generation) { network = null; start() }
                    }
                }
            }
        }
    }

    private suspend fun runSession(peer: AndroidPeer, name: String, outgoing: Boolean, localSelection: Boolean, owner: AndroidPeerSdk) {
        val id = peer.peerId().toHex()
        remember(id, name); paired = owner.pairedPeers().map { it.peerId.toHex() }.toSet()
        connectedId = id; connectedName = name
        val business = DemoSession(peer, storage, files, history, name, { auto(id) }, { visible })
        session = business
        lastNotice = null
        lastSessionWorking = false
        try {
            business.start()
            connecting = false
            if (outgoing) send(business)
            var idleSince = SystemClock.elapsedRealtime()
            while (true) {
                val ui = business.ui.value
                reflectSession(ui)
                if (!ui.connected) break
                if (ui.file != null || ui.pending != null || ui.queued > 0 || ui.batchPrompt != null) idleSince = SystemClock.elapsedRealtime()
                val idleLimit = if (localSelection) 3_000L else 8_000L
                if (SystemClock.elapsedRealtime() - idleSince > idleLimit) break
                delay(300)
            }
        } finally {
            reflectSession(business.ui.value)
            seenAt[id] = SystemClock.elapsedRealtime()
            session = null; connectedId = null; connectedName = null; connecting = false
            try { business.shutdown() }
            catch (failure: Exception) { Log.w("Mercury", "Session cleanup stopped (${failure.javaClass.simpleName})") }
            finally { reflectSession(business.ui.value) }
        }
    }

    private fun reflectSession(ui: SessionUi) {
        val message = ui.notice
        val working = ui.connected && (ui.file != null || ui.pending != null || ui.queued > 0 || ui.batchPrompt != null)
        if (working && !lastSessionWorking) error = null
        lastSessionWorking = working
        if (message != lastNotice) {
            if (message != null) error = message
            else if (error == lastNotice) error = null
            lastNotice = message
        }
    }

    private fun send(business: DemoSession) {
        val current = files.records()
        if (current.isEmpty()) { error = "请先选择待发文件"; return }
        error = null
        business.sendFiles(current)
    }

    private fun choose(id: String, sending: Boolean) {
        if (sending && id !in paired) throw IllegalArgumentException("请先配对设备")
        if (sending && files.records().isEmpty()) throw IllegalArgumentException("请先选择待发文件")
        val active = session
        if (active != null) {
            if (id == connectedId && sending) send(active)
            else throw IllegalStateException("当前已有连接，请稍后重试")
            return
        }
        if (connecting || selectedId != null || waitingFor != null) throw IllegalStateException("当前正在连接")
        val target = rows.values.firstOrNull { rowId(it) == id }
        if (target == null && !(sending && recent(id))) throw IllegalArgumentException("设备当前离线")
        error = null
        stage = "正在查找设备"
        waitingFor = if (target == null) id else null
        selectedId = target?.id; wantSend = sending
        selectionDeadline = SystemClock.elapsedRealtime() + 8_000
    }

    suspend fun action(action: String, data: JSObject): JSObject {
        when (action) {
            "snapshot" -> Unit
            "foreground" -> foreground(data.getBoolean("value"))
            "remove" -> {
                if ((session?.ui?.value?.queued ?: 0) > 0) throw IllegalStateException("请等待当前传输结束")
                files.remove(data.getString("id"))
            }
            "rename" -> {
                val name = data.getString("name").trim()
                require(name.isNotEmpty() && cleanName(name) == name) { "设备名称无效（最多 48 个 UTF-8 字节）" }
                settings.edit().putString("device-name", name).apply()
                if (session == null && !connecting) restart()
            }
            "pair" -> choose(data.getString("id"), false)
            "send" -> choose(data.getString("id"), true)
            "forget" -> restartLock.withLock {
                val id = data.getString("id")
                stopAndJoin()
                val handle = AndroidPeerSdk.open(app, directory = identity)
                try { handle.revoke(peerBytes(id)); paired = handle.pairedPeers().map { it.peerId.toHex() }.toSet() }
                finally { withContext(Dispatchers.IO + NonCancellable) { handle.close() }; start() }
                labels.edit().remove(id).apply(); settings.edit().remove("auto-receive:$id").apply()
            }
            "auto" -> {
                val id = data.getString("id")
                require(id in paired) { "设备尚未配对" }
                settings.edit().putBoolean("auto-receive:$id", data.getBoolean("value")).apply()
            }
            "respond" -> {
                val id = data.getString("id"); val value = data.getString("value")
                if (prompt?.getString("id") == id) {
                    if (prompt?.getString("kind") == "code") { if (value == "no") restart() }
                    else answer?.complete(value)
                } else session?.approve(id, value == "yes")
            }
            "cancel" -> if (connecting || selectedId != null || session == null) restart() else session?.cancelFile()
            "deleteReceived" -> withContext(Dispatchers.IO) {
                val record = history.records().firstOrNull { it.id == data.getString("id") && it.uri != null }
                    ?: throw IllegalArgumentException("收件文件不可用")
                storage.deleteReceived(record)
                history.deleted(record)
            }
            "clear" -> withContext(Dispatchers.IO) { history.clear() }
            "dismiss" -> { error = null; lastNotice = session?.ui?.value?.notice }
            "refresh" -> if (session == null && !connecting) restart()
            else -> throw IllegalArgumentException("无法执行该操作")
        }
        return snapshot()
    }

    suspend fun snapshot(): JSObject {
        runCatching { if (files.importSharehub()) scope.launch { files.warmUp() } }.onFailure { error = it.message ?: "导入分享文件失败" }
        val current = session?.ui?.value
        current?.let(::reflectSession)
        val active = current?.takeIf { it.connected }
        val peers = LinkedHashMap<String, JSObject>()
        for (id in paired) peers[id] = JSObject().put("id", id).put("name", knownName(id))
            .put("online", id == connectedId || recent(id)).put("paired", true).put("auto", auto(id))
        for (row in rows.values) {
            val id = rowId(row)
            val trusted = id in paired
            if (visible || trusted) peers[id] = JSObject().put("id", id).put("name", if (trusted && !row.hasLan) knownName(id) else label(row))
                .put("online", true).put("paired", trusted).put("auto", auto(id))
        }
        val records = withContext(Dispatchers.IO) { history.records() }
        val result = JSObject().put("name", localName()).put("android", true)
            .put("peers", JSONArray(peers.values.toList()))
            .put("files", JSONArray(files.records().map { JSObject().put("id", it.id).put("name", it.name).put("size", it.size) }))
            .put("history", JSONArray(records.map { JSObject().put("id", it.id).put("name", it.name).put("peer", it.peer)
                .put("size", it.size).put("time", it.time).put("incoming", it.direction == "接收")
                .put("status", it.result).put("shareable", it.uri != null).put("deletable", it.uri != null) }))
            .put("stage", stage).put("busy", connecting || waitingFor != null || selectedId != null || active?.file != null || active?.pending != null || (active?.queued ?: 0) > 0)
            .put("error", error)
        active?.let { ui ->
            (ui.file ?: ui.pending)?.let { file ->
                result.put("active", JSObject().put("name", file.name).put("peer", connectedName)
                    .put("bytes", file.bytes).put("size", file.size).put("incoming", ui.incoming).put("index", ui.index).put("count", ui.count)
                    .put("phase", file.phase.name.lowercase()))
            }
        }
        val receive = active?.batchPrompt?.let { batch -> JSObject().put("id", batch.id).put("kind", "receive")
            .put("message", batch.books.take(4).joinToString("\n") { it.name } + if (batch.books.size > 4) "\n…" else "")
            .put("count", batch.books.size).put("size", batch.books.sumOf { it.size }).put("peer", connectedName) }
            ?: active?.file?.takeIf { it.phase == FilePhase.ASKING }?.let { file -> JSObject().put("id", file.id).put("kind", "receive")
                .put("message", file.name).put("count", 1).put("size", file.size).put("peer", connectedName) }
        (prompt ?: receive)?.let { result.put("prompt", it) }
        return result
    }

    suspend fun prepareShare(id: String): JSObject = withContext(Dispatchers.IO) {
        val record = history.records().firstOrNull { it.id == id && it.uri != null } ?: throw IllegalArgumentException("收件文件不可用")
        val uri = Uri.parse(record.uri)
        val safe = BookFormat.name(record.name, false).value
        val directory = File(app.cacheDir, "mercury-share/$id").apply { mkdirs() }
        val target = File(directory, safe)
        val source = app.contentResolver.openInputStream(uri) ?: throw IllegalArgumentException("收件文件不可用")
        source.use { input -> target.outputStream().use { output -> input.copyTo(output) } }
        JSObject().put("url", Uri.fromFile(target).toString()).put("name", safe)
            .put("mimeType", app.contentResolver.getType(uri) ?: "application/octet-stream")
    }

    private fun peerBytes(hex: String): ByteArray {
        require(hex.length == 64 && hex.all { it in "0123456789abcdef" })
        return ByteArray(32) { hex.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
    }

    fun working() = session?.ui?.value?.let { it.connected && (it.file != null || it.pending != null || it.queued > 0) } == true
    fun warn(message: String) { error = message }
}
