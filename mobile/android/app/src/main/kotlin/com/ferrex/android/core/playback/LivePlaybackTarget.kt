@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import androidx.media3.common.C
import androidx.media3.common.Player
import androidx.media3.common.TrackSelectionOverride
import androidx.media3.exoplayer.ExoPlayer
import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.receiver.Media3NativeQueue
import com.ferrex.android.core.playback.receiver.captureNativePlaybackFacts
import com.ferrex.android.core.playback.receiver.toReceiverWireContext
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.combine

/** Projection and ordinary input adapter for the service's existing Media3 host. */
internal class LivePlaybackTarget(private val host: PlaybackSessionHost, private val scope: CoroutineScope,
    private val now: () -> Long, private val publish: (LivePlaybackState) -> Unit,
    private val result: (WireUuid, LiveOutcome, Long?) -> Unit,
    private val authority: () -> ReceiverPlaybackAuthority? = { null },
    private val stop: suspend (LiveServerMessage.Execute, Long) -> Boolean = { _, _ -> false },
    private val nativeObservationEnabled: () -> Boolean = { false },
    private val publicationWithheld: () -> Boolean = { false }) {
    private var sequence = 0L
    private var last: LivePlaybackState? = null
    private var active = false
    private var connectionGeneration = 0L
    private val requests = linkedMapOf<WireUuid, Job>()
    private val seen = linkedMapOf<WireUuid, Long>()
    private var addresses = emptyMap<String, TrackSelectionOverride>()
    init {
        scope.launch { combine(host.state, host.updates) { _, _ -> Unit }.collect { if (active) { emit(); sample() } } }
        scope.launch { while (isActive) { delay(1000); if (active) sample() } }
    }
    fun cancel(id: WireUuid) { requests.remove(id)?.cancel() }
    fun connected() { active = true; emit(force = true) }
    fun refreshAuthority() { if (active) emit(force = true) }
    fun disconnected() { active = false; connectionGeneration++; requests.values.toList().forEach(Job::cancel); requests.clear() }
    private suspend fun sample() {
        if (publicationWithheld()) return
        val player = host.player as? ExoPlayer ?: return
        val generation = host.nativeGeneration
        val barrier = runCatching { Media3NativeQueue.after(player) }.getOrNull() ?: return
        runCatching { barrier.join() }.onSuccess {
            if (host.player === player && host.nativeGeneration == generation && active && !publicationWithheld() &&
                player.playbackState in setOf(Player.STATE_READY, Player.STATE_ENDED)) {
                host.receiverActualPositions.sampled(generation, player.currentPosition.coerceAtLeast(0), player.duration.takeIf { it >= 0 })
                emit(force = true)
            }
        }
    }
    private fun emit(force: Boolean = false): LivePlaybackState {
        val facts = host.captureNativePlaybackFacts()
        addresses = facts.addresses.mapValues { it.value.override }
        val snapshot = LivePlaybackState(sequence, facts.generation, facts.context, facts.state,
            facts.position, facts.volume, facts.audio, facts.subtitles, facts.selectedAudio, facts.selectedSubtitle,
            ReceiverCapabilities(emptyList(), facts.actions), authority()?.session, authority()?.controlEpoch ?: 0, facts.observationRevision.takeIf { nativeObservationEnabled() })
        if (force || snapshot != last) { last = snapshot.copy(sequence = ++sequence); if (active && !publicationWithheld()) publish(requireNotNull(last)) }
        return requireNotNull(last)
    }
    fun execute(request: LiveServerMessage.Execute, deadline: Long) {
        seen.entries.removeAll { it.value <= now() }
        if (request.id in seen) return
        if (publicationWithheld() && request.action != LiveControl.Stop) { result(request.id, LiveOutcome.Rejected, null); return }
        if (!active || deadline <= now() || requests.size >= 64 || seen.size >= 256) { result(request.id, LiveOutcome.Rejected, null); return }
        val ownership = authority()
        fun authorityCurrent(): Boolean = if (request.session == null && request.controlEpoch == 0L) true else {
            val current = authority()
            current != null && current.incarnation == request.incarnation && current.session == request.session &&
                current.controlEpoch == request.controlEpoch && (request.action == LiveControl.Stop ||
                transferContextCompatible(current.context, host.context?.toReceiverWireContext()))
        }
        if (!authorityCurrent()) {
            result(request.id, LiveOutcome.Rejected, null); return
        }
        if (request.action == LiveControl.Stop) {
            if (ownership == null || request.session == null || ownership.session != request.session ||
                ownership.incarnation != request.incarnation || ownership.controlEpoch != request.controlEpoch) {
                result(request.id, LiveOutcome.Rejected, null); return
            }
            requests.values.toList().forEach(Job::cancel); requests.clear()
            seen[request.id] = now() + 5000
            val connection = connectionGeneration
            val task = scope.launch(start = CoroutineStart.LAZY) {
                try {
                    val stopped = withTimeoutOrNull((deadline - now()).coerceAtLeast(1)) { stop(request, deadline) } == true
                    if (connection == connectionGeneration) {
                        val state = emit(force = true)
                        result(request.id, if (stopped && state.state == RuntimeState.Idle) LiveOutcome.Observed else LiveOutcome.Expired,
                            state.sequence.takeIf { stopped })
                    }
                } finally { requests.remove(request.id) }
            }
            requests[request.id] = task; task.start(); return
        }
        val player = host.player as? ExoPlayer ?: run { result(request.id, LiveOutcome.Rejected, null); return }
        val action = request.action
        val expectedGeneration = when (action) { is LiveControl.Seek -> action.generation; is LiveControl.Audio -> action.generation; is LiveControl.Subtitle -> action.generation; else -> null }
        val generation = host.nativeGeneration
        emit()
        val track = when (action) { is LiveControl.Audio -> addresses[action.trackId]; is LiveControl.Subtitle -> action.trackId?.let(addresses::get); else -> null }
        val valid = when (action) {
            is LiveControl.Volume -> action.level in 0..1000
            is LiveControl.Seek -> action.positionMs >= 0 && (player.duration <= 0 || action.positionMs <= player.duration)
            is LiveControl.Audio -> track != null && track.mediaTrackGroup.type == C.TRACK_TYPE_AUDIO
            is LiveControl.Subtitle -> action.trackId == null || track?.mediaTrackGroup?.type == C.TRACK_TYPE_TEXT
            else -> true
        }
        if (!valid) { result(request.id, LiveOutcome.Rejected, null); return }
        seen[request.id] = now() + 5000
        val connection = connectionGeneration
        val job = scope.launch(start = CoroutineStart.LAZY) {
            try {
                val admitted = CompletableDeferred<PlaybackControlResult>()
                val seekAfter = host.receiverActualPositions.retained(generation)?.eventSequence ?: 0
                val control = when (action) {
                    LiveControl.Play -> PlaybackControl.SetPlaying(true)
                    LiveControl.Pause -> PlaybackControl.SetPlaying(false)
                    LiveControl.Stop -> error("Stop uses the priority native closure path")
                    is LiveControl.Seek -> PlaybackControl.Seek(action.positionMs)
                    is LiveControl.Volume -> PlaybackControl.Volume(action.level / 1000f)
                    is LiveControl.Muted -> PlaybackControl.Muted(action.muted)
                    is LiveControl.Audio, is LiveControl.Subtitle -> {
                        val type = if (action is LiveControl.Audio) C.TRACK_TYPE_AUDIO else C.TRACK_TYPE_TEXT
                        PlaybackControl.Tracks(player.trackSelectionParameters.buildUpon().clearOverridesOfType(type)
                            .setTrackTypeDisabled(type, track == null).apply { if (track != null) addOverride(track) }.build())
                    }
                }
                host.dispatchControl(control, expectedGeneration ?: generation, origin = PlaybackInputOrigin.Receiver,
                    stillCurrent = { isActive && active && connection == connectionGeneration && now() < deadline && authorityCurrent() },
                    completed = { admitted.complete(it) })
                val dispatch = withTimeoutOrNull((deadline - now()).coerceAtLeast(1)) { admitted.await() }
                if (dispatch != PlaybackControlResult.Applied) {
                    if (connection == connectionGeneration) result(request.id,
                        if (dispatch == PlaybackControlResult.Rejected && now() < deadline) LiveOutcome.Rejected else LiveOutcome.Expired, null)
                    return@launch
                }
                val applied = player
                if (host.player !== applied || host.nativeGeneration != generation || !authorityCurrent()) {
                    result(request.id, LiveOutcome.Rejected, null); return@launch
                }
                val barrier = Media3NativeQueue.after(applied)
                barrier.join()
                while (isActive && connection == connectionGeneration && now() < deadline && host.player === applied) {
                    sample()
                    val state = emit()
                    if (host.nativeGeneration != generation || !authorityCurrent()) { result(request.id, LiveOutcome.Rejected, null); return@launch }
                    val observed = when (action) {
                        LiveControl.Play -> state.state == RuntimeState.Playing
                        LiveControl.Pause -> state.state == RuntimeState.Paused
                        LiveControl.Stop -> false
                        is LiveControl.Seek -> state.position?.let { it.eventSequence > seekAfter && kotlin.math.abs(it.positionMs - action.positionMs) <= 1000 } == true
                        is LiveControl.Volume -> state.volume?.level == action.level
                        is LiveControl.Muted -> state.volume?.muted == action.muted
                        is LiveControl.Audio -> state.selectedAudio == action.trackId
                        is LiveControl.Subtitle -> state.selectedSubtitle == action.trackId
                    }
                    if (observed) { result(request.id, LiveOutcome.Observed, state.sequence); return@launch }
                    delay(20)
                }
                if (connection == connectionGeneration) result(request.id, LiveOutcome.Expired, null)
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { if (connection == connectionGeneration) result(request.id, LiveOutcome.Expired, null) }
            finally { requests.remove(request.id) }
        }
        requests[request.id] = job
        job.start()
    }
}
