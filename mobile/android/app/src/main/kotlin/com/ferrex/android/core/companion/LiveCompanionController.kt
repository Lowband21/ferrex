package com.ferrex.android.core.companion

import android.content.SharedPreferences
import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.*

/** Read-only identity of the selected subscription, independent of position/volume updates. */
internal data class SelectedCompanionPlayback(val receiver: ReceiverKey, val generation: Long, val context: PlaybackContext)

/** Device choice is scoped to the server and account, independently of grants,
 * receiver incarnations, media generations, and content-cache publications. */
internal class LiveCompanionController(
    private val controller: CompanionController, private val preferences: SharedPreferences,
    private val now: () -> Long, private val display: CompanionDisplayCache,
) {
    lateinit var connection: LiveCompanionConnection
    private var own: LiveTargetKey? = null
    private var selected: LiveTargetKey? = null
    private var connectionId: String? = null
    private var targets = emptyList<LiveTarget>()
    private var snapshot: Pair<LiveTarget, LivePlaybackState>? = null
    private var durable: CompanionObservation? = null
    internal var changed: () -> Unit = {}
    private fun storage(key: LiveTargetKey) = "${key.serverId.value}/${key.accountId.value}"
    fun restore(scope: LiveTargetKey): LiveTargetKey? {
        own = scope
        selected = preferences.getString(storage(scope), null)?.let { runCatching { liveJson.decodeFromString<LiveTargetKey>(it) }.getOrNull() }
            ?.takeIf { it.serverId == scope.serverId && it.accountId == scope.accountId }
        return selected
    }
    fun refresh(): Boolean = connection.refresh(selected).also { if (it) changed() }
    fun selectedPlayback(): SelectedCompanionPlayback? {
        val (target, actual) = snapshot ?: return null
        if (connectionId == null || target.key != selected || targets.none {
                it.key == target.key && it.receiver.incarnation == target.receiver.incarnation }) return null
        val receiver = ReceiverKey(target.receiver.deviceSessionId.value, target.receiver.incarnation.value)
        val state = controller.state.value
        val selection = state.selection ?: return null
        val observation = state.observation ?: return null
        if (!state.observationFresh || selection.target.key != receiver ||
            selection.liveConnectionId != connectionId || observation.receiver != receiver ||
            observation.localGeneration != actual.generation) return null
        return SelectedCompanionPlayback(receiver, actual.generation, actual.context ?: return null)
    }
    /** Reproject authorized presentation facts without sending or replaying a control. */
    fun refreshDisplay() = project()
    fun choose(key: ReceiverKey): Boolean {
        val target = targets.singleOrNull { it.receiver.deviceSessionId.value == key.deviceSessionId && it.receiver.incarnation.value == key.incarnation } ?: return false
        selected = target.key; snapshot = null
        preferences.edit().putString(storage(target.key), liveJson.encodeToString(target.key)).apply()
        connection.subscribe(target.key); project(); changed(); return true
    }
    fun disconnected() { connectionId = null; targets = emptyList(); snapshot = null; durable = null; project() }
    fun publishDurable(selection: CompanionSelection, observation: CompanionObservation) {
        durable = observation
        project()
        controller.publishLiveGrant(selection)
    }
    fun queue(observation: CompanionObservation) { durable = observation; project() }
    fun event(message: LiveServerMessage) {
        var admissionChanged = false
        when (message) {
            is LiveServerMessage.Welcome -> { own = message.target.key; connectionId = message.connectionId.value }
            is LiveServerMessage.Directory -> {
                val scope = own ?: return
                if (message.targets.any { it.key.accountId != scope.accountId || it.key.serverId != scope.serverId }) return
                targets = message.targets
                if (snapshot?.first?.let { previous -> targets.none { it.key == previous.key && it.receiver.incarnation == previous.receiver.incarnation } } == true) snapshot = null
            }
            is LiveServerMessage.State -> {
                if (message.target.key != selected || targets.none { it.key == message.target.key && it.receiver.incarnation == message.target.receiver.incarnation }) return
                val previous = snapshot?.takeIf { it.first.receiver.incarnation == message.target.receiver.incarnation }?.second
                if (message.state.sequence <= (previous?.sequence ?: 0) || message.state.generation < (previous?.generation ?: 1)) return
                admissionChanged = previous?.context != message.state.context || previous?.generation != message.state.generation ||
                    previous?.controlEpoch != message.state.controlEpoch || previous?.session != message.state.session ||
                    previous?.state != message.state.state || previous?.capabilities != message.state.capabilities
                snapshot = message.target to message.state
            }
            else -> return
        }
        project()
        // Admission reads must see this projection, including readiness-only changes. Position
        // samples do not trigger HTTP reads and a healthy unchanged target is not polled.
        if (admissionChanged) changed()
    }
    fun request(command: CompanionCommand, generation: Long) = connection.request(
        requireNotNull(targets.singleOrNull { it.key == selected }), command, generation,
        controller.state.value.observation?.logicalSession, controller.state.value.observation?.controlEpoch ?: 0)
    fun stopMoveOwner(receiver: ReceiverKey, session: PlaybackSessionFence, controlEpoch: Long): java.util.concurrent.CompletableFuture<CompanionReceipt>? {
        val target = targets.singleOrNull { it.receiver.deviceSessionId.value == receiver.deviceSessionId && it.receiver.incarnation.value == receiver.incarnation } ?: return null
        return connection.request(target, CompanionCommand.Stop, 0, session, controlEpoch)
    }
    private fun project() {
        val actual = snapshot?.second
        val durable = durable?.takeIf { it.receiver.incarnation == snapshot?.first?.receiver?.incarnation?.value && it.localGeneration == actual?.generation &&
            it.sessionId == when (val c = actual.context) { is PlaybackContext.Ordinary -> c.binding.viewingId.value; is PlaybackContext.FiniteChannel -> c.ticket.sessionId.value; is PlaybackContext.PersonalChannel -> c.ticket.sessionId.value; null -> null } }
        val ordinary = setOf(CompanionCapability.Play, CompanionCapability.Pause, CompanionCapability.Seek, CompanionCapability.Volume,
            CompanionCapability.Mute, CompanionCapability.AudioTrack, CompanionCapability.SubtitleTrack, CompanionCapability.Stop)
        val allowed = actual?.capabilities?.actions?.neutral().orEmpty() + durable?.capabilities.orEmpty().minus(ordinary) +
            if (actual?.session != null && actual.context != null) setOf(CompanionCapability.Stop) else emptySet()
        val mapped = targets.map { target -> CompanionTarget(
            ReceiverKey(target.receiver.deviceSessionId.value, target.receiver.incarnation.value), target.receiver.deviceName,
            when (target.receiver.platform) { ReceiverPlatform.Iced -> CompanionPlatform.Iced; ReceiverPlatform.AndroidTv -> CompanionPlatform.AndroidTv; ReceiverPlatform.AndroidPhone -> CompanionPlatform.AndroidPhone },
            Long.MAX_VALUE, if (target.key == selected) allowed else emptySet()) }
        val target = targets.singleOrNull { it.key == selected }
        val chosen = target?.let { t -> mapped.single { it.key.incarnation == t.receiver.incarnation.value } }
        val observation = if (actual != null && chosen != null) {
            val context = actual.context
            val session = when (context) { is PlaybackContext.Ordinary -> context.binding.viewingId.value; is PlaybackContext.FiniteChannel -> context.ticket.sessionId.value; is PlaybackContext.PersonalChannel -> context.ticket.sessionId.value; null -> null }
            val kind = when (context) { is PlaybackContext.Ordinary -> if (context.binding.mediaId.kind == MediaId.Kind.Movie) CompanionContextKind.OrdinaryMovie else CompanionContextKind.OrdinaryEpisode
                is PlaybackContext.FiniteChannel -> CompanionContextKind.FiniteChannel; is PlaybackContext.PersonalChannel -> CompanionContextKind.PersonalChannel; null -> null }
            val title = context?.let(display::display)
            CompanionObservation(chosen.key, actual.sequence, session, 0, actual.controlEpoch, session, title?.title.orEmpty(), title?.subtitle,
                CompanionPlaybackStatus.valueOf(actual.state.name), actual.position?.positionMs, actual.position?.durationMs,
                now(), Long.MAX_VALUE, allowed, volume = actual.volume?.level?.div(1000f), muted = actual.volume?.muted,
                audioTracks = actual.audioTracks.mapIndexed { index, track -> CompanionTrack(track.id, track.companionLabel(false, index), track.id == actual.selectedAudio) },
                subtitleTracks = actual.subtitleTracks.mapIndexed { index, track -> CompanionTrack(track.id, track.companionLabel(true, index), track.id == actual.selectedSubtitle) },
                localGeneration = actual.generation, contextKind = kind, logicalSession = actual.session).let { live -> if (durable == null) live else live.copy(
                    sessionRevision = durable.sessionRevision, controlEpoch = if (actual.session != null) actual.controlEpoch else durable.controlEpoch, next = durable.next,
                    queueRevision = durable.queueRevision, oneOffs = durable.oneOffs, continuation = durable.continuation,
                    queueBoundaryPending = durable.queueBoundaryPending, sessionPlayback = durable.sessionPlayback) }
        } else null
        controller.publishLive(mapped, chosen, connectionId, observation)
    }
}
