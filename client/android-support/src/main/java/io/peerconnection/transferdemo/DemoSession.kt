package io.peerconnection.transferdemo

import android.util.Log
import android.os.SystemClock
import io.peerconnection.android.AndroidPeer
import io.peerconnection.android.AndroidPeerEvent
import io.peerconnection.android.AndroidPipe
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

internal enum class FilePhase { PREPARING, WAITING, ASKING, SENDING, RECEIVING, VERIFYING, CANCELLING }
internal data class FileUi(val id: String, val name: String, val size: Long, val bytes: Long, val phase: FilePhase)
internal data class SessionUi(
    val ready: Boolean = false,
    val connected: Boolean = true,
    val file: FileUi? = null,
    val pending: FileUi? = null,
    val saved: ReceivedBook? = null,
    val notice: String? = null,
    val terminalNotice: Boolean = false,
    val queued: Int = 0,
    val index: Int = 1,
    val count: Int = 1,
    val incoming: Boolean = false,
    val batchPrompt: DemoMessage.Batch? = null,
)

internal fun validAutoHello(hello: DemoMessage.Hello): Boolean =
    hello.network == "auto" && hello.seen == null && hello.platform in setOf("android", "windows", "kindle")

internal fun matchingAutoPlatform(reply: DemoReply, requestPlatform: String): String? =
    reply.platform?.takeIf { reply.error == null && reply.network == "auto" && it == requestPlatform &&
        it in setOf("android", "windows", "kindle") }

internal class DemoSession(
    private val peer: AndroidPeer,
    private val storage: BookStorage,
    private val outbox: PendingFiles,
    private val persistentHistory: TransferHistory,
    private val peerLabel: String,
    private val autoReceive: () -> Boolean,
    private val foreground: () -> Boolean,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val gate = Mutex()
    private val normalCalls = Semaphore(4)
    private val controlCalls = Semaphore(4)
    private val closing = AtomicBoolean()
    private val closed = CompletableDeferred<Result<Unit>>()
    private val helloDone = CompletableDeferred<Unit>()
    private val incomingPlatform = CompletableDeferred<String>()
    private val activity = AtomicLong(SystemClock.elapsedRealtime())
    private val history = RecentTransactions(SystemClock::elapsedRealtime)
    private val state = MutableStateFlow(SessionUi())
    val ui = state.asStateFlow()
    private val network = "auto"
    private val local = "android"
    private var remote: String? = null
    private var file: FileWork? = null
    private var batch: Job? = null
    private var batchCancelled = false
    private var outgoingBatchId: String? = null
    private var incomingBatch: DemoMessage.Batch? = null
    private var batchApproval: CompletableDeferred<Boolean>? = null
    private var receiveDecisionCancelled = false
    private var batchIndex = 0
    private var batchDeadline = 0L
    private var violations = 0

    private sealed class FileWork(val id: String) {
        lateinit var job: Job
        var pipe: AndroidPipe? = null
        var cancelled = false
        var offer: BookOffer? = null
        var accepted = false
        var announced = false
        var completed: BookOutcome? = null
        var progress = 0L
    }
    private class Sending(id: String) : FileWork(id)
    private class Receiving(book: BookOffer) : FileWork(book.id) {
        val approval = CompletableDeferred<Boolean>()
        val ticket = CompletableDeferred<AndroidPeerEvent.PipeRequest>()
        init { offer = book }
    }

    suspend fun start() {
        scope.launch { pump() }
        val reply = request(DemoMessage.Hello(local, network))
        val received = withTimeout(8_000) { incomingPlatform.await() }
        val platform = matchingAutoPlatform(reply, received) ?: throw DemoFailure(DemoError.MISMATCH)
        gate.withLock { ready(platform) }
        scope.launch {
            while (isActive) {
                delay(1_000)
                gate.withLock { expireIncomingBatch() }
                if (SystemClock.elapsedRealtime() - activity.get() >= 10_000) {
                    runCatching { peer.notify(DemoProtocol.encode(DemoMessage.Idle)) }
                    touch()
                }
            }
        }
    }

    fun sendFiles(items: List<PendingFile>) = scope.launch {
        if (items.isEmpty()) return@launch
        val owner = checkNotNull(currentCoroutineContext()[Job])
        val batchId = DemoProtocol.newId()
        val title = if (items.size > 1) "${items.size} 个文件" else items[0].name
        val admitted = gate.withLock {
            expireIncomingBatch()
            if (batch != null || file != null || incomingBatch != null || batchApproval != null || !state.value.ready || closing.get()) false
            else {
                batch = owner
                batchCancelled = false
                outgoingBatchId = if (items.size > 1) batchId else null
                state.update { it.copy(queued = items.size, count = items.size, index = 1, incoming = false,
                    notice = null, terminalNotice = false, pending = FileUi(batchId, title, 0L, 0L, FilePhase.PREPARING)) }
                true
            }
        }
        if (!admitted) { notice("已有文件任务"); return@launch }
        var sent = 0
        var manifestSent = false
        val prepared = mutableListOf<StagedBook>()
        try {
            if (items.size > 1) {
                val start = SystemClock.elapsedRealtime()
                for (item in items) prepared += outbox.stage(item, remote == "kindle")
                Log.d("Mercury", "Prepared ${items.size} files in ${SystemClock.elapsedRealtime() - start} ms")
                if (gate.withLock { batchCancelled }) return@launch
                val total = prepared.fold(0L) { size, book -> Math.addExact(size, book.offer.size) }
                state.update { it.copy(pending = FileUi(batchId, title, total, 0L, FilePhase.WAITING)) }
                manifestSent = true
                request(DemoMessage.Batch(batchId, prepared.map { it.offer }), 70_000)
                manifestSent = false
            }
            for ((index, item) in items.withIndex()) {
                val source = prepared.getOrNull(index)
                val work = Sending(source?.offer?.id ?: DemoProtocol.newId())
                work.job = owner
                if (!gate.withLock {
                    state.update { it.copy(index = index + 1) }
                    owner.isActive && !batchCancelled && claim(work, FilePhase.PREPARING, source?.offer?.name ?: "准备文件", source?.offer?.size ?: 0)
                }) break
                sendBook(work, item, source)
                if (work.completed?.state != BookState.SAVED) break
                sent++
                outbox.remove(item.id)
                state.update { it.copy(queued = items.size - index - 1) }
            }
            if (items.size > 1) {
                if (sent == items.size) {
                    if (state.value.notice == "连接已中断，请检查对方收件箱") notice(null)
                } else if (gate.withLock { !batchCancelled }) {
                    val remainder = "还有 ${items.size - sent} 个文件未发送"
                    notice(listOfNotNull(state.value.notice, remainder).joinToString("\n"))
                }
            }
        } catch (failure: CancellationException) { throw failure }
        catch (failure: Exception) {
            val reason = transferError(failure)
            notice(when {
                reason == DemoError.REJECTED -> "对方已拒绝接收，待发文件已保留"
                !state.value.connected || failure is io.peerconnection.android.AndroidPeerException.Disconnected -> "连接已中断，待发文件已保留"
                manifestSent && reason == DemoError.EXPIRED -> "等待对方接收超时，待发文件已保留"
                else -> "发送未完成 · ${readable(reason)}"
            }, terminal = reason == DemoError.REJECTED || reason == DemoError.CANCELLED)
            if (manifestSent) {
                for (source in prepared) runCatching {
                    persistentHistory.record(source.offer, peerLabel, true, BookOutcome.failed(reason))
                }
            }
        }
        finally {
            withContext(NonCancellable) {
                gate.withLock {
                    if (batch === owner) {
                        batch = null
                        outgoingBatchId = null
                        state.update { it.copy(queued = 0, index = 1, count = 1, pending = null) }
                    }
                }
            }
        }
    }

    fun approve(id: String, allow: Boolean) = scope.launch {
        gate.withLock {
            if (state.value.batchPrompt?.id == id) batchApproval?.complete(allow && foreground())
            else (file as? Receiving)?.takeIf { it.id == id }?.approval?.complete(allow && foreground())
        }
    }

    fun cancelFile() = scope.launch {
        var cancelGrantedReceive = false
        val pendingSend = gate.withLock {
            batchCancelled = true
            val waitingReceive = batchApproval != null || incomingBatch != null
            cancelGrantedReceive = incomingBatch != null && file == null
            if (batchApproval != null) receiveDecisionCancelled = true
            batchApproval?.complete(false)
            if (waitingReceive) {
                clearIncomingBatch()
                notice("已取消接收", terminal = true)
            }
            if (file?.completed == null) {
                when (file) {
                    is Sending -> notice("已取消发送，待发文件已保留", terminal = true)
                    is Receiving -> notice("已取消接收", terminal = true)
                    null -> Unit
                }
            }
            if (file == null && batch != null) {
                notice("已取消发送，待发文件已保留", terminal = true)
                outgoingBatchId to batch
            } else null
        }
        pendingSend?.second?.cancel()
        pendingSend?.first?.let { id -> runCatching { request(DemoMessage.Cancel(id)) } }
        cancelWork(notifyRemote = true)
        if (cancelGrantedReceive) peer.close()
    }

    suspend fun shutdown() {
        if (closing.compareAndSet(false, true)) {
            withContext(NonCancellable + Dispatchers.IO) {
                var failure: Throwable? = null
                try {
                    gate.withLock { batchCancelled = true }
                    cancelWork(notifyRemote = true)
                    peer.close()
                } catch (problem: Throwable) {
                    failure = problem
                    peer.close()
                } finally {
                    scope.cancel()
                    scope.coroutineContext[Job]?.join()
                    closed.complete(failure?.let { Result.failure(it) } ?: Result.success(Unit))
                }
            }
        }
        closed.await().getOrThrow()
    }

    private suspend fun pump() {
        try {
            while (currentCoroutineContext().isActive && !closing.get()) {
                when (val event = peer.nextEvent()) {
                    null -> Unit
                    AndroidPeerEvent.Disconnected -> break
                    is AndroidPeerEvent.Call -> dispatch(event)
                    is AndroidPeerEvent.PipeRequest -> routePipe(event)
                    is AndroidPeerEvent.Notification -> notification(event)
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // The service owns transport shutdown once the event pump ends.
        } finally {
            if (!closing.get()) markDisconnected("连接已中断，请检查对方收件箱")
        }
    }

    private suspend fun dispatch(call: AndroidPeerEvent.Call) {
        val message = try {
            DemoProtocol.decode(call.data)
        } catch (failure: DemoFailure) {
            reply(call, DemoReply(failure.requestId, failure.reason))
            violation()
            return
        }
        val slots = if (message is DemoMessage.Status || message is DemoMessage.Cancel) controlCalls else normalCalls
        if (!slots.tryAcquire()) { reply(call, DemoReply(message.id, DemoError.BUSY)); return }
        val worker = scope.launch(start = CoroutineStart.LAZY) {
            when (message) {
                is DemoMessage.Hello -> incomingHello(call, message)
                is DemoMessage.Offer -> receiveBook(call, message, checkNotNull(currentCoroutineContext()[Job]))
                is DemoMessage.Batch -> receiveBatch(call, message)
                is DemoMessage.Status -> reply(call, gate.withLock { status(message.id) })
                is DemoMessage.Cancel -> reply(call, remoteCancel(message.id))
                else -> { reply(call, DemoReply(message.id, DemoError.BAD_REQUEST)); violation() }
            }
        }
        worker.invokeOnCompletion { slots.release(); call.close() }
        worker.start()
    }

    private suspend fun incomingHello(call: AndroidPeerEvent.Call, hello: DemoMessage.Hello) {
        val reply = gate.withLock {
            val correct = validAutoHello(hello) && (remote == null || remote == hello.platform)
            if (!correct) DemoReply(error = DemoError.MISMATCH)
            else if (!incomingPlatform.complete(hello.platform) && incomingPlatform.await() != hello.platform)
                DemoReply(error = DemoError.MISMATCH)
            else DemoReply(platform = local, network = network)
        }
        reply(call, reply)
        if (reply.error != null) markDisconnected("应用协议不匹配")
    }

    private suspend fun notification(event: AndroidPeerEvent.Notification) {
        val message = try { DemoProtocol.decode(event.data) } catch (_: DemoFailure) { violation(); return }
        when (message) {
            is DemoMessage.Progress -> gate.withLock {
                val work = (file as? Sending)?.takeIf { it.id == message.id && !it.cancelled } ?: return@withLock
                val offer = work.offer ?: return@withLock
                if (message.bytes > work.progress && message.bytes <= offer.size) {
                    work.progress = message.bytes
                    state.update { view -> view.copy(file = view.file?.copy(bytes = maxOf(view.file.bytes, message.bytes))) }
                }
            }
            DemoMessage.Idle -> Unit
            else -> violation()
        }
    }

    private suspend fun routePipe(event: AndroidPeerEvent.PipeRequest) {
        val id = DemoProtocol.pipeId(event.name)
        val routed = gate.withLock {
            val work = file as? Receiving
            work != null && work.id == id && work.accepted && !work.cancelled && work.ticket.complete(event)
        }
        if (!routed) event.close()
    }

    private fun ready(platform: String) {
        remote = platform
        state.update { it.copy(ready = true) }
        helloDone.complete(Unit)
    }

    private fun claim(work: FileWork, phase: FilePhase, name: String, size: Long): Boolean {
        if (file != null || !state.value.ready || closing.get()) return false
        file = work
        state.update { it.copy(file = FileUi(work.id, name, size, 0, phase), pending = null, notice = null,
            terminalNotice = false, incoming = work is Receiving) }
        touch()
        return true
    }

    private fun progress(work: FileWork, value: Long, phase: FilePhase) {
        state.update { view ->
            val current = view.file
            if (current?.id == work.id && current.phase != FilePhase.CANCELLING) {
                view.copy(file = current.copy(bytes = maxOf(current.bytes, value), phase = phase))
            } else view
        }
    }

    private fun notice(text: String?, terminal: Boolean = false) {
        state.update { previous ->
            if (previous.terminalNotice && text != null && !terminal) previous
            else previous.copy(notice = text, terminalNotice = terminal && text != null)
        }
    }
    private fun touch() { activity.set(SystemClock.elapsedRealtime()) }
    private fun markDisconnected(message: String) { state.update {
        val unfinishedFile = it.file?.let { file -> file.id != it.saved?.offer?.id } == true
        val working = unfinishedFile || it.pending != null || it.queued > 0 || it.batchPrompt != null
        it.copy(connected = false, notice = it.notice ?: if (working) message else null)
    } }

    private suspend fun violation() = gate.withLock {
        if (++violations >= 3) markDisconnected("对端重复发送无效消息")
    }

    private suspend fun request(message: DemoMessage, timeout: Long = 5_000): DemoReply {
        val reply = DemoProtocol.decodeReply(peer.call(DemoProtocol.encode(message), timeout), message)
        reply.error?.let { throw DemoFailure(it) }
        return reply
    }

    private suspend fun reply(call: AndroidPeerEvent.Call, reply: DemoReply) {
        runCatching { call.reply(DemoProtocol.encodeReply(reply)) }
    }

    private fun status(id: String): DemoReply {
        val active = file as? Receiving
        val outcome = if (active?.id == id) active.completed ?: BookOutcome(
            if (state.value.file?.phase == FilePhase.VERIFYING) BookState.VERIFYING else BookState.RECEIVING,
        ) else history[id]?.file
        return if (outcome != null) DemoReply(id, outcome = outcome) else DemoReply(id, DemoError.UNKNOWN_ID)
    }

    private suspend fun remoteCancel(id: String): DemoReply {
        val cancelledBatch = gate.withLock {
            if (state.value.batchPrompt?.id == id || incomingBatch?.id == id) {
                if (batchApproval != null) receiveDecisionCancelled = true
                batchApproval?.complete(false)
                clearIncomingBatch()
                notice("对方已取消发送", terminal = true)
                true
            } else false
        }
        if (cancelledBatch) {
            cancelWork(notifyRemote = false)
            return DemoReply(id, outcome = BookOutcome(BookState.CANCELLED))
        }
        val work = gate.withLock { file?.takeIf { it.id == id } }
        if (work != null) {
            if (work is Sending) notice("对方已取消接收，待发文件已保留", terminal = true)
            else notice("对方已取消发送", terminal = true)
            cancelWork(notifyRemote = false, exact = work)
        }
        return gate.withLock { status(id) }.let { result ->
            if (work is Sending && result.error == DemoError.UNKNOWN_ID) DemoReply(id, outcome = BookOutcome(BookState.CANCELLED)) else result
        }
    }

    private suspend fun cancelWork(notifyRemote: Boolean, exact: FileWork? = null) {
        val action = gate.withLock {
            val work = file?.takeIf { (exact == null || it === exact) && !it.cancelled && it.completed == null }
                ?: return
            work.cancelled = true
            if (work is Receiving) work.completed = BookOutcome(BookState.CANCELLED)
            state.update { it.copy(file = it.file?.copy(phase = FilePhase.CANCELLING)) }
            work to work.announced
        }
        val (work, announced) = action
        if (work.job !== currentCoroutineContext()[Job]) work.job.cancel()
        gate.withLock { work.pipe }?.close()
        if (notifyRemote && announced) {
            val outcome = runCatching { request(DemoMessage.Cancel(work.id)).outcome }.getOrNull()
            if (work is Sending) notice(when (outcome?.state) {
                BookState.SAVED -> if (savedMatches(outcome, work.offer)) null else "保存回执不匹配，请检查对方收件箱"
                BookState.CANCELLED -> "文件已取消"
                else -> "已停止发送，结果未知，请检查对方收件箱"
            })
        }
    }

    private fun savedMatches(outcome: BookOutcome, offer: BookOffer?): Boolean =
        offer != null && outcome.size == offer.size && outcome.sha256 == offer.sha256

    private suspend fun sendBook(work: Sending, item: PendingFile, prepared: StagedBook? = null) {
        var opened: AndroidPipe? = null
        var outcome: BookOutcome? = null
        try {
            run {
                val source = prepared ?: run {
                    val start = SystemClock.elapsedRealtime()
                    val book = outbox.stage(item, remote == "kindle")
                    Log.d("Mercury", "Prepared file in ${SystemClock.elapsedRealtime() - start} ms")
                    book.copy(offer = book.offer.copy(id = work.id))
                }
                gate.withLock {
                    if (work.cancelled) throw DemoFailure(DemoError.CANCELLED)
                    work.offer = source.offer
                    work.announced = true
                    state.update { it.copy(file = FileUi(work.id, source.offer.name, source.offer.size, 0, FilePhase.WAITING)) }
                }
                request(DemoMessage.Offer(source.offer), 70_000)
                gate.withLock { work.accepted = true }
                val pipe = peer.openPipe(DemoProtocol.pipeName(work.id), 15_000)
                opened = pipe
                gate.withLock {
                    if (work.cancelled) throw DemoFailure(DemoError.CANCELLED)
                    work.pipe = pipe
                }
                val result = SessionFiles.send(pipe, source, { bytes -> progress(work, bytes, if (bytes == source.offer.size) FilePhase.VERIFYING else FilePhase.SENDING) }) {
                    request(DemoMessage.Status(work.id)).outcome
                }
                outcome = result.book
                val terminal = result.book
                notice(when (terminal?.state) {
                    BookState.SAVED -> when {
                        !savedMatches(terminal, source.offer) -> "保存回执不匹配，请检查对方收件箱"
                        else -> null
                    }
                    BookState.CANCELLED -> "对方已取消接收"
                    BookState.FAILED -> "对方未保存 · ${readable(checkNotNull(terminal.error))}"
                    else -> "结果未知，请检查对方收件箱"
                })
            }
        } catch (_: TimeoutCancellationException) {
            // The timeout can happen after a remote commit. The terminal reply controls the outcome.
            cancelWork(notifyRemote = true, exact = work)
            if (!work.announced) notice("文件准备超时")
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            val error = transferError(failure)
            if (!work.cancelled) {
                if (work.accepted) {
                    val remote = runCatching { request(DemoMessage.Cancel(work.id)).outcome }.getOrNull()
                    outcome = remote
                    notice(when {
                        remote?.state == BookState.SAVED && savedMatches(remote, work.offer) -> null
                        remote?.state == BookState.CANCELLED -> "发送已停止 · ${readable(error)}"
                        else -> "传输未确认，请检查对方收件箱"
                    })
                } else {
                    outcome = BookOutcome.failed(error)
                    notice(if (error == DemoError.REJECTED) "对方已拒绝接收，待发文件已保留" else "文件未发送 · ${readable(error)}",
                        terminal = error == DemoError.REJECTED || error == DemoError.CANCELLED)
                }
            }
        } finally {
            withContext(NonCancellable) {
                opened?.close()
                gate.withLock {
                    val saved = outcome?.takeIf { it.state != BookState.SAVED || savedMatches(it, work.offer) }
                    work.completed = saved
                    work.offer?.let {
                        history.remember(DemoMessage.Offer(it), saved)
                        runCatching { persistentHistory.record(it, peerLabel, true, saved) }.onFailure { notice("无法保存历史记录") }
                    }
                    release(work)
                }
            }
        }
    }

    private suspend fun receiveBook(call: AndroidPeerEvent.Call, declaration: DemoMessage.Offer, worker: Job) {
        val offer = declaration.book
        if (!state.value.ready && withTimeoutOrNull(8_000) { helloDone.await() } == null) {
            reply(call, DemoReply(offer.id, DemoError.MISMATCH)); return
        }
        val checked = runCatching {
            BookFormat.check(offer, remote == "kindle")
        }.exceptionOrNull()
        if (checked != null) { reply(call, DemoReply(offer.id, transferError(checked))); return }
        val work = Receiving(offer).also { it.job = worker; it.announced = true }
        val refusal = gate.withLock { admit(work, declaration) }
        if (refusal != null) { reply(call, DemoReply(offer.id, refusal)); return }

        var pending: PendingBook? = null
        var opened: AndroidPipe? = null
        var replied = false
        var refusalReason: DemoError? = null
        try {
            run {
                val approval = withTimeoutOrNull(60_000) { work.approval.await() }
                if (approval != true) throw DemoFailure(if (approval == null) DemoError.EXPIRED else DemoError.REJECTED)
                val destination = storage.reserve(offer)
                pending = destination
                gate.withLock {
                    if (work.cancelled) throw DemoFailure(DemoError.CANCELLED)
                    work.accepted = true
                    progress(work, 0, FilePhase.WAITING)
                }
                replied = true
                call.reply(DemoProtocol.encodeReply(DemoReply(offer.id)))
                val pipeRequest = withTimeoutOrNull(15_000) { work.ticket.await() } ?: throw DemoFailure(DemoError.EXPIRED)
                val pipe = pipeRequest.accept()
                opened = pipe
                gate.withLock {
                    if (work.cancelled) throw DemoFailure(DemoError.CANCELLED)
                    work.pipe = pipe
                }
                val updates = Channel<Long>(Channel.CONFLATED)
                val reporter = scope.launch {
                    for (count in updates) runCatching {
                        peer.notify(DemoProtocol.encode(DemoMessage.Progress(offer.id, count)))
                    }
                }
                try {
                    var last = 0L
                    SessionFiles.receive(pipe, destination) { size ->
                        val now = SystemClock.elapsedRealtime()
                        if (now - last >= 250L || size == offer.size) {
                            progress(work, size, FilePhase.RECEIVING)
                            if (now - last >= 250L) { updates.trySend(size); last = now }
                        }
                    }
                } finally {
                    updates.close()
                    reporter.cancel()
                }
                progress(work, offer.size, FilePhase.VERIFYING)
                storage.preparePublication(destination)
                withContext(NonCancellable) {
                    gate.withLock {
                        if (work.cancelled || closing.get()) throw DemoFailure(DemoError.CANCELLED)
                        val received = storage.commit(destination)
                        work.completed = BookOutcome.saved(offer)
                        state.update { it.copy(saved = received, notice = null, terminalNotice = false) }
                    }
                }
                pipe.finish(30_000)
            }
        } catch (_: TimeoutCancellationException) {
            refusalReason = DemoError.EXPIRED
        } catch (cancelled: CancellationException) {
            refusalReason = DemoError.CANCELLED
            throw cancelled
        } catch (failure: Exception) {
            refusalReason = transferError(failure)
        } finally {
            withContext(NonCancellable) {
                val reason = refusalReason ?: DemoError.IO
                val outcome = gate.withLock {
                    work.accepted = false
                    work.completed ?: (if (work.cancelled) BookOutcome(BookState.CANCELLED) else BookOutcome.failed(reason))
                        .also { work.completed = it }
                }
                if (!replied) reply(call, DemoReply(offer.id, reason))
                if (outcome.state != BookState.SAVED) {
                    pending?.let { runCatching { storage.discard(it) } }
                    if (!work.cancelled) {
                        opened?.let { runCatching { it.finish(5_000) } }
                        notice(when (reason) {
                            DemoError.REJECTED -> "已拒绝接收"
                            DemoError.CANCELLED -> "已取消接收"
                            DemoError.EXPIRED -> "接收请求已过期"
                            else -> "文件未保存 · ${readable(reason)}"
                        }, terminal = reason == DemoError.REJECTED || reason == DemoError.CANCELLED)
                    } else notice("已取消接收", terminal = true)
                }
                opened?.close()
                if (work.ticket.isCompleted) runCatching { work.ticket.await().close() } else work.ticket.cancel()
                gate.withLock {
                    history.remember(declaration, outcome)
                    runCatching { persistentHistory.record(offer, peerLabel, false, outcome, state.value.saved?.takeIf { it.offer.id == offer.id }) }.onFailure { notice("无法保存历史记录") }
                    if (incomingBatch != null) {
                        if (outcome.state != BookState.SAVED || ++batchIndex == incomingBatch!!.books.size) clearIncomingBatch()
                        else {
                            batchDeadline = SystemClock.elapsedRealtime() + 30_000
                            val next = checkNotNull(incomingBatch).books[batchIndex]
                            state.update { it.copy(pending = FileUi(next.id, next.name, next.size, 0L, FilePhase.WAITING), index = batchIndex + 1) }
                        }
                    }
                    release(work)
                }
            }
        }
    }

    private fun admit(work: Receiving, declaration: DemoMessage.Offer): DemoError? {
        if (!state.value.ready || closing.get()) return DemoError.MISMATCH
        val id = declaration.book.id
        history.replay(declaration)?.let { return it.error }
        val existing = file
        if (batch != null && existing == null) return DemoError.BUSY
        if (existing != null) {
            return if (existing.id == id && existing.offer != declaration.book) DemoError.CONFLICT else DemoError.BUSY
        }

        if (batchApproval != null) return DemoError.BUSY
        expireIncomingBatch()
        val reserved = incomingBatch
        if (reserved != null && reserved.books[batchIndex] != declaration.book) {
            clearIncomingBatch()
            notice("接收文件清单不匹配")
            return DemoError.CONFLICT
        }
        state.update { it.copy(index = if (reserved != null) batchIndex + 1 else 1, count = reserved?.books?.size ?: 1) }
        val automatic = reserved != null || autoReceive()
        check(claim(work, if (automatic) FilePhase.WAITING else FilePhase.ASKING, declaration.book.name, declaration.book.size))
        if (automatic) work.approval.complete(true)
        return null
    }

    private fun clearIncomingBatch() {
        incomingBatch = null
        batchIndex = 0
        batchDeadline = 0L
        state.update { it.copy(pending = null, batchPrompt = null) }
    }

    private fun expireIncomingBatch() {
        if (incomingBatch != null && file == null && SystemClock.elapsedRealtime() > batchDeadline) {
            clearIncomingBatch()
            notice("接收请求已过期")
        }
    }

    private suspend fun receiveBatch(call: AndroidPeerEvent.Call, declaration: DemoMessage.Batch) {
        if (!state.value.ready && withTimeoutOrNull(8_000) { helloDone.await() } == null) {
            reply(call, DemoReply(declaration.id, DemoError.MISMATCH)); return
        }
        val validation = runCatching {
            var total = 0L
            declaration.books.forEach {
                BookFormat.check(it, remote == "kindle")
                total = Math.addExact(total, it.size)
            }
        }.exceptionOrNull()
        if (validation != null) { reply(call, DemoReply(declaration.id, transferError(validation))); return }
        val decision = CompletableDeferred<Boolean>()
        val admitted = gate.withLock {
            expireIncomingBatch()
            if (file != null || batch != null || incomingBatch != null || batchApproval != null || closing.get()) false
            else {
                batchApproval = decision
                receiveDecisionCancelled = false
                state.update { it.copy(incoming = true, count = declaration.books.size, index = 1, notice = null, terminalNotice = false,
                    pending = FileUi(declaration.id, "${declaration.books.size} 个文件", declaration.books.sumOf { book -> book.size }, 0L, FilePhase.ASKING)) }
                if (autoReceive()) decision.complete(true)
                else state.update { it.copy(batchPrompt = declaration) }
                true
            }
        }
        if (!admitted) { reply(call, DemoReply(declaration.id, DemoError.BUSY)); return }
        var error: DemoError? = DemoError.REJECTED
        try {
            val accepted = withTimeoutOrNull(60_000) { decision.await() }
            error = when (accepted) { true -> null; false -> DemoError.REJECTED; null -> DemoError.EXPIRED }
        } finally {
            gate.withLock {
                if (receiveDecisionCancelled) error = DemoError.CANCELLED
                receiveDecisionCancelled = false
                batchApproval = null
                state.update { it.copy(batchPrompt = null) }
                if (error == null) {
                    incomingBatch = declaration
                    batchDeadline = SystemClock.elapsedRealtime() + 30_000
                    state.update { ui -> ui.copy(pending = ui.pending?.copy(phase = FilePhase.WAITING)) }
                } else {
                    clearIncomingBatch()
                    if (state.value.notice == null) notice(when (error) {
                        DemoError.REJECTED -> "已拒绝接收"
                        DemoError.CANCELLED -> "已取消接收"
                        else -> "接收请求已过期"
                    }, terminal = error == DemoError.REJECTED || error == DemoError.CANCELLED)
                }
            }
        }
        reply(call, DemoReply(declaration.id, error))
    }

    private fun release(work: FileWork) {
        if (file === work) {
            file = null
            state.update { it.copy(file = null) }
            touch()
        }
    }
}

internal fun readable(error: DemoError): String = when (error) {
    DemoError.UNSAFE_NAME -> "文件名不安全"
    DemoError.UNSUPPORTED_FILE_TYPE -> "目标设备不支持此文件或文件内容无效"
    DemoError.TOO_LARGE -> "Kindle 文件超过 1 GiB"
    DemoError.NO_SPACE -> "存储空间不足"
    DemoError.HASH, DemoError.LENGTH -> "文件校验未通过"
    DemoError.REJECTED -> "对方拒绝或暂时无法接收"
    DemoError.EXPIRED -> "请求已过期"
    DemoError.CANCELLED -> "操作已取消"
    DemoError.BUSY -> "对方正在处理文件"
    DemoError.MISMATCH, DemoError.VERSION, DemoError.BAD_REQUEST -> "应用协议不匹配"
    else -> "网络或存储操作失败"
}
