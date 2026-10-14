@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback

import android.os.Looper
import com.ferrex.android.core.companion.*
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.*

/** Binds the reviewed neutral companion owner to this host; contains no wire DTOs or HTTP commands. */
internal class CompanionSessionBridge(
    private val host: PlaybackSessionHost,
    private val controller: CompanionController,
    scope: CoroutineScope,
    private val nowMillis: () -> Long,
    private val isLocalDestination: (ReceiverKey) -> Boolean,
) : AutoCloseable {
    private data class SelectionKey(val fence: CompanionReadFence, val receiver: ReceiverKey, val grant: String, val revision: Long)
    private var selected: SelectionKey? = null
    private var binding: Binding? = null
    private var closed = false
    private val subscription = scope.launch {
        controller.state.collect { state ->
            val selection = state.selection ?: return@collect // Host's captured predicate immediately fences the previous target.
            val fence = controller.readFence() ?: return@collect
            val key = SelectionKey(fence, selection.target.key, selection.grantId, selection.grantRevision)
            if (state.destinationStatus != DestinationStatus.Selected) return@collect
            if (key == selected) { host.refreshRemotePresentation(); return@collect }
            if (isLocalDestination(key.receiver)) {
                selected = key
                binding = null
                host.selectLocal() // Selecting local control never starts or restarts local playback.
            } else {
                selected = key // A denied service start is not automatically retried on passive observations.
                val adapter = Binding(key, CompanionRemotePlayer(controller, scope, Looper.getMainLooper(), nowMillis))
                if (host.selectRemote(adapter)) {
                    selected = key
                    binding = adapter
                } else adapter.close() // Surface unavailable service through caller state; no Activity fallback or automatic retry.
            }
        }
    }
    private val expiry = scope.launch {
        while (isActive) {
            controller.expire()
            val state = controller.state.value
            val now = nowMillis()
            val deadlines = buildList {
                state.selection?.let { add(it.validUntilMillis); add(it.target.eligibleUntilMillis) }
                if (state.observationFresh) state.observation?.let { add(it.freshUntilMillis) }
                state.targets.filter { it.eligibleUntilMillis > now }.forEach { add(it.eligibleUntilMillis) }
            }
            delay((deadlines.filter { it > now }.minOrNull()?.minus(now) ?: 1000L).coerceIn(1L, 1000L))
        }
    }

    /** Exact typed mute/track/one-off/transfer requests; future means local enqueue only. */
    fun request(command: CompanionCommand, expectedControlGeneration: Long): ListenableFuture<*> {
        val current = binding
        if (closed || expectedControlGeneration != host.controlGeneration || current?.isCurrent() != true) {
            return Futures.immediateFailedFuture<Unit>(IllegalStateException("Companion control selection changed"))
        }
        return current.player.request(command)
    }
    fun captureNext(expectedControlGeneration: Long): CompanionDisplayedCommand? {
        val current = binding
        if (closed || expectedControlGeneration != host.controlGeneration || current?.isCurrent() != true) return null
        val command = current.player.nextCommand() ?: return null
        val displayed = controller.state.value
        if (displayed.observation?.next != command.kind || !CompanionController.canRequest(displayed, command, nowMillis())) return null
        val fence = CompanionActionFence.capture(displayed) ?: return null
        return CompanionDisplayedCommand(command, fence)
    }
    /** Atomic displayed-source capture, rather than rebinding an old notification to current playback. */
    fun request(displayed: CompanionDisplayedCommand, expectedControlGeneration: Long): ListenableFuture<*> {
        val current = binding
        if (closed || expectedControlGeneration != host.controlGeneration || current?.isCurrent() != true)
            return Futures.immediateFailedFuture<Unit>(IllegalStateException("Companion control selection changed"))
        val receipt = controller.request(displayed)
        if (receipt.isCompletedExceptionally) {
            try { receipt.join() } catch (failure: java.util.concurrent.CompletionException) {
                return Futures.immediateFailedFuture<Unit>(failure.cause ?: failure)
            }
        }
        return Futures.immediateVoidFuture()
    }

    private inner class Binding(val key: SelectionKey, override val player: CompanionRemotePlayer) : RemotePlaybackBinding {
        private var released = false
        override val changes get() = controller.state
        override fun isCurrent(): Boolean {
            if (closed || released || controller.readFence() != key.fence) return false
            val state = controller.state.value
            val selection = state.selection ?: return false
            val now = nowMillis()
            return state.destinationStatus == DestinationStatus.Selected && selection.target.key == key.receiver &&
                selection.grantId == key.grant && selection.grantRevision == key.revision && selection.authority == state.authority &&
                state.destination?.key == key.receiver && selection.validUntilMillis > now && selection.target.eligibleUntilMillis > now &&
                state.targets.any { it.key == key.receiver && it.eligibleUntilMillis > now }
        }
        override fun expiresInMillis(): Long {
            val selection = controller.state.value.selection ?: return 1
            val target = controller.state.value.targets.singleOrNull { it.key == key.receiver } ?: return 1
            return (minOf(selection.validUntilMillis, selection.target.eligibleUntilMillis, target.eligibleUntilMillis) - nowMillis()).coerceAtLeast(1)
        }
        override fun close() {
            if (released) return
            released = true
            player.release() // Never stop the receiver or clear retained controller uncertainty.
        }
    }

    override fun close() {
        if (closed) return
        closed = true
        subscription.cancel()
        expiry.cancel()
        binding?.close()
        binding = null
    }
}
