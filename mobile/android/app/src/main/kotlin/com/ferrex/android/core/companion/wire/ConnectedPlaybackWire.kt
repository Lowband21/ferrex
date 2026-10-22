package com.ferrex.android.core.companion.wire

import java.util.UUID
import kotlinx.serialization.KSerializer
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.SerializationException
import kotlinx.serialization.descriptors.buildClassSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder
import kotlinx.serialization.json.*

/** Exact JSON DTOs from reviewed service e3c9dee5; no URI/ticket synthesis or policy conversion. */
@Serializable
@JvmInline
value class WireUuid(val value: String) {
    init { require(runCatching { UUID.fromString(value).let { it.toString() == value && it != UUID(0, 0) } }.getOrDefault(false)) { "Invalid UUID" } }
}

@Serializable(with = MediaIdSerializer::class)
data class MediaId(val kind: Kind, val id: WireUuid) {
    enum class Kind { Movie, Episode, Series, Season }
    val playable: Boolean get() = kind == Kind.Movie || kind == Kind.Episode
}
object MediaIdSerializer : KSerializer<MediaId> {
    override val descriptor = buildClassSerialDescriptor("FerrexMediaID")
    override fun serialize(encoder: Encoder, value: MediaId) {
        val json = encoder as? JsonEncoder ?: throw SerializationException("JSON required")
        json.encodeJsonElement(buildJsonObject { put(value.kind.name, value.id.value) })
    }
    override fun deserialize(decoder: Decoder): MediaId {
        val json = decoder as? JsonDecoder ?: throw SerializationException("JSON required")
        val obj = json.decodeJsonElement() as? JsonObject ?: throw SerializationException("Invalid MediaID")
        val entry = obj.entries.singleOrNull() ?: throw SerializationException("Invalid MediaID")
        val primitive = entry.value as? JsonPrimitive ?: throw SerializationException("Invalid MediaID")
        if (!primitive.isString) throw SerializationException("Invalid MediaID")
        val kind = MediaId.Kind.entries.singleOrNull { it.name == entry.key } ?: throw SerializationException("Unsupported MediaID")
        return MediaId(kind, WireUuid(primitive.content))
    }
}
@Serializable enum class CanonicalProvider { @SerialName("tmdb") Tmdb }
@Serializable sealed class CanonicalMediaKey {
    @Serializable @SerialName("movie") data class Movie(val provider: CanonicalProvider, @SerialName("movie_id") val movieId: Long) : CanonicalMediaKey()
    @Serializable @SerialName("episode") data class Episode(val provider: CanonicalProvider, @SerialName("series_id") val seriesId: Long,
        @SerialName("season_number") val seasonNumber: Int, @SerialName("episode_number") val episodeNumber: Int) : CanonicalMediaKey()
    fun validate() { when (this) {
        is Movie -> require(movieId > 0)
        is Episode -> require(seriesId > 0 && seasonNumber in 0..65535 && episodeNumber in 0..65535)
    } }
}
@Serializable enum class ProgressPolicy { @SerialName("ordinary") Ordinary, @SerialName("independent") Independent }
@Serializable enum class StartIntent { @SerialName("resume") Resume, @SerialName("replay_from_beginning") ReplayFromBeginning }
@Serializable data class OrdinaryViewingBinding(
    val version: Int, @SerialName("viewing_id") val viewingId: WireUuid, @SerialName("media_id") val mediaId: MediaId,
    @SerialName("canonical_media_key") val canonicalMediaKey: CanonicalMediaKey, @SerialName("device_id") val deviceId: WireUuid,
    @SerialName("delivery_id") val deliveryId: WireUuid, @SerialName("server_generation") val serverGeneration: Long,
    val revision: Long, @SerialName("progress_policy") val progressPolicy: ProgressPolicy,
)
@Serializable data class ChannelPlaybackTicket(
    @SerialName("directive_id") val directiveId: WireUuid, @SerialName("channel_id") val channelId: WireUuid,
    @SerialName("session_id") val sessionId: WireUuid, @SerialName("occurrence_id") val occurrenceId: WireUuid,
    @SerialName("server_generation") val serverGeneration: Long, @SerialName("lease_epoch") val leaseEpoch: Long? = null,
    @SerialName("media_id") val mediaId: MediaId, @SerialName("resume_position_ms") val resumePositionMs: Long,
)
@Serializable data class ChannelViewingBinding(
    val version: Int, @SerialName("turn_id") val turnId: WireUuid, @SerialName("source_id") val sourceId: WireUuid,
    @SerialName("viewing_id") val viewingId: WireUuid, @SerialName("canonical_media_key") val canonicalMediaKey: CanonicalMediaKey,
    @SerialName("progress_policy") val progressPolicy: ProgressPolicy, @SerialName("cursor_id") val cursorId: WireUuid? = null,
    @SerialName("cursor_cycle") val cursorCycle: Long? = null,
)
/** Rust serde(flatten): ticket fields stay at this object's top level; viewing_binding is required. */
@Serializable data class PersonalChannelPlaybackTicket(
    @SerialName("directive_id") val directiveId: WireUuid, @SerialName("channel_id") val channelId: WireUuid,
    @SerialName("session_id") val sessionId: WireUuid, @SerialName("occurrence_id") val occurrenceId: WireUuid,
    @SerialName("server_generation") val serverGeneration: Long, @SerialName("lease_epoch") val leaseEpoch: Long? = null,
    @SerialName("media_id") val mediaId: MediaId, @SerialName("resume_position_ms") val resumePositionMs: Long,
    @SerialName("viewing_binding") val viewingBinding: ChannelViewingBinding,
) {
    fun ticket() = ChannelPlaybackTicket(directiveId, channelId, sessionId, occurrenceId, serverGeneration, leaseEpoch, mediaId, resumePositionMs)
}
@Serializable enum class ContextKind { @SerialName("ordinary") Ordinary, @SerialName("finite_channel") FiniteChannel, @SerialName("personal_channel") PersonalChannel }
@Serializable sealed class PlaybackContext {
    @Serializable @SerialName("ordinary") data class Ordinary(val binding: OrdinaryViewingBinding) : PlaybackContext()
    @Serializable @SerialName("finite_channel") data class FiniteChannel(@SerialName("mode_revision") val modeRevision: Long,
        @SerialName("session_revision") val sessionRevision: Long, val ticket: ChannelPlaybackTicket) : PlaybackContext()
    @Serializable @SerialName("personal_channel") data class PersonalChannel(@SerialName("mode_revision") val modeRevision: Long,
        @SerialName("session_revision") val sessionRevision: Long, val ticket: PersonalChannelPlaybackTicket) : PlaybackContext()
    fun contextKind(): ContextKind = when (this) { is Ordinary -> ContextKind.Ordinary; is FiniteChannel -> ContextKind.FiniteChannel; is PersonalChannel -> ContextKind.PersonalChannel }
    fun validate() { when (this) {
        is Ordinary -> { require(binding.version == 1 && binding.mediaId.playable && binding.serverGeneration > 0 && binding.revision >= 0 && binding.progressPolicy == ProgressPolicy.Ordinary); binding.canonicalMediaKey.validate() }
        is FiniteChannel -> { require(modeRevision >= 0 && sessionRevision >= 0); validateTicket(ticket) }
        is PersonalChannel -> {
            require(modeRevision >= 0 && sessionRevision >= 0); validateTicket(ticket.ticket())
            val b = ticket.viewingBinding; require(b.version == 1); b.canonicalMediaKey.validate()
            when (b.progressPolicy) {
                ProgressPolicy.Ordinary -> require(b.cursorId == null && b.cursorCycle == null)
                ProgressPolicy.Independent -> require(b.cursorId != null && b.cursorCycle != null && b.cursorCycle >= 0)
            }
        }
    } }
}
private fun validateTicket(t: ChannelPlaybackTicket) { require(t.serverGeneration > 0 && (t.leaseEpoch == null || t.leaseEpoch >= 0) && t.mediaId.playable && t.resumePositionMs >= 0) }
@Serializable data class ReceiverFence(val incarnation: WireUuid, @SerialName("control_epoch") val controlEpoch: Long, @SerialName("local_generation") val localGeneration: Long) {
    fun validate() { require(controlEpoch >= 0 && localGeneration > 0) }
}
@Serializable data class ConfirmedPosition(@SerialName("event_sequence") val eventSequence: Long, @SerialName("position_ms") val positionMs: Long, @SerialName("duration_ms") val durationMs: Long?) {
    fun validate() { require(eventSequence > 0 && positionMs >= 0 && (durationMs == null || durationMs >= 0)) }
}
@Serializable enum class RuntimeState { @SerialName("idle") Idle, @SerialName("loading") Loading, @SerialName("playing") Playing, @SerialName("paused") Paused, @SerialName("seeking") Seeking, @SerialName("ended") Ended, @SerialName("failed") Failed }
@Serializable data class PlayerVolume(val level: Int, val muted: Boolean)
@Serializable data class Track(val id: String, val label: String, val language: String?)
@Serializable enum class ActionKind {
    @SerialName("play") Play, @SerialName("pause") Pause, @SerialName("seek") Seek,
    @SerialName("next_episode") NextEpisode, @SerialName("next_item") NextItem, @SerialName("next_turn") NextTurn,
    @SerialName("set_volume") SetVolume, @SerialName("set_muted") SetMuted,
    @SerialName("select_audio") SelectAudio, @SerialName("select_subtitle") SelectSubtitle,
    @SerialName("play_selected") PlaySelected, @SerialName("queue_remove") QueueRemove, @SerialName("queue_move") QueueMove, @SerialName("transfer") Transfer,
}
@Serializable data class ReceiverCapabilities(val contexts: List<ContextKind>, val actions: List<ActionKind>)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class ReceiverSnapshot(
    val version: Int, val fence: ReceiverFence, val sequence: Long, val context: PlaybackContext?, val state: RuntimeState,
    val position: ConfirmedPosition?, val volume: PlayerVolume?, @SerialName("audio_tracks") val audioTracks: List<Track>,
    @SerialName("subtitle_tracks") val subtitleTracks: List<Track>, @SerialName("selected_audio") val selectedAudio: String?,
    @SerialName("selected_subtitle") val selectedSubtitle: String?, val capabilities: ReceiverCapabilities,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("native_observation_revision") val nativeObservationRevision: Long? = null,
) {
    fun expected() = ExpectedPlayback(fence, sequence, context)
    fun validate() {
        require(version == 1 && sequence > 0 && (nativeObservationRevision == null || nativeObservationRevision > 0)); fence.validate(); context?.validate(); position?.validate()
        if (context == null) require(state == RuntimeState.Idle && position == null)
        else require(state != RuntimeState.Idle && context.contextKind() in capabilities.contexts)
        require(volume == null || volume.level in 0..1000)
        for (tracks in listOf(audioTracks, subtitleTracks)) {
            require(tracks.size <= 64 && tracks.map { it.id }.distinct().size == tracks.size)
            tracks.forEach { require(boundedText(it.id, 128) && boundedText(it.label, 256) && (it.language == null || boundedText(it.language, 32))) }
        }
        require(selectedAudio == null || audioTracks.any { it.id == selectedAudio })
        require(selectedSubtitle == null || subtitleTracks.any { it.id == selectedSubtitle })
        require(capabilities.contexts.distinct().size == capabilities.contexts.size && capabilities.actions.distinct().size == capabilities.actions.size)
    }
}
private fun boundedText(s: String, limit: Int) = s.isNotEmpty() && s.toByteArray().size <= limit && s.none { it.isISOControl() }
@Serializable data class ExpectedPlayback(val fence: ReceiverFence, @SerialName("snapshot_sequence") val snapshotSequence: Long, val context: PlaybackContext?)
@Serializable sealed class StartTarget {
    @Serializable @SerialName("ordinary_media") data class OrdinaryMedia(@SerialName("media_id") val mediaId: MediaId, val intent: StartIntent) : StartTarget()
    @Serializable @SerialName("finite_channel") data class FiniteChannel(@SerialName("channel_id") val channelId: WireUuid) : StartTarget()
    @Serializable @SerialName("personal_channel") data class PersonalChannel(@SerialName("channel_id") val channelId: WireUuid) : StartTarget()
}
@Serializable enum class Placement { @SerialName("now") Now, @SerialName("next") Next }
@Serializable sealed class Action {
    @Serializable @SerialName("play") data object Play : Action()
    @Serializable @SerialName("pause") data object Pause : Action()
    @Serializable @SerialName("seek") data class Seek(@SerialName("position_ms") val positionMs: Long) : Action()
    @Serializable @SerialName("next_episode") data object NextEpisode : Action()
    @Serializable @SerialName("next_item") data object NextItem : Action()
    @Serializable @SerialName("next_turn") data object NextTurn : Action()
    @Serializable @SerialName("set_volume") data class SetVolume(val level: Int) : Action()
    @Serializable @SerialName("set_muted") data class SetMuted(val muted: Boolean) : Action()
    @Serializable @SerialName("select_audio") data class SelectAudio(@SerialName("track_id") val trackId: String) : Action()
    @Serializable @SerialName("select_subtitle") data class SelectSubtitle(@SerialName("track_id") val trackId: String?) : Action()
    @Serializable @SerialName("play_selected") data class PlaySelected(val target: StartTarget, val placement: Placement) : Action()
    @Serializable @SerialName("queue_remove") data class QueueRemove(@SerialName("entry_id") val entryId: WireUuid, @SerialName("expected_queue_revision") val expectedQueueRevision: Long) : Action()
    @Serializable @SerialName("queue_move") data class QueueMove(@SerialName("entry_id") val entryId: WireUuid, @SerialName("before_entry_id") val beforeEntryId: WireUuid?, @SerialName("expected_queue_revision") val expectedQueueRevision: Long) : Action()
    fun actionKind(): ActionKind = when (this) {
        Play -> ActionKind.Play; Pause -> ActionKind.Pause; is Seek -> ActionKind.Seek
        NextEpisode -> ActionKind.NextEpisode; NextItem -> ActionKind.NextItem; NextTurn -> ActionKind.NextTurn
        is SetVolume -> ActionKind.SetVolume; is SetMuted -> ActionKind.SetMuted; is SelectAudio -> ActionKind.SelectAudio; is SelectSubtitle -> ActionKind.SelectSubtitle
        is PlaySelected -> ActionKind.PlaySelected; is QueueRemove -> ActionKind.QueueRemove; is QueueMove -> ActionKind.QueueMove
    }
}
@Serializable data class SubmitCommand(val version: Int, @SerialName("operation_id") val operationId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, @SerialName("expires_at") val expiresAt: String,
    @SerialName("grant_id") val grantId: WireUuid, @SerialName("grant_revision") val grantRevision: Long,
    val expected: ExpectedPlayback, val action: Action)
@Serializable enum class Execution { @SerialName("pending") Pending, @SerialName("authorized") Authorized, @SerialName("observed") Observed,
    @SerialName("failed_before_effect") FailedBeforeEffect, @SerialName("unknown") Unknown, @SerialName("cancelled") Cancelled,
    @SerialName("superseded") Superseded, @SerialName("expired") Expired }
@Serializable sealed class ObservedEffect {
    @Serializable @SerialName("queue_changed") data class QueueChanged(val revision: Long, @SerialName("entry_id") val entryId: WireUuid) : ObservedEffect()
    @Serializable @SerialName("playback_state") data class PlaybackState(val playing: Boolean) : ObservedEffect()
    @Serializable @SerialName("seek") data class Seek(val position: ConfirmedPosition) : ObservedEffect()
    @Serializable @SerialName("volume") data class Volume(val volume: PlayerVolume) : ObservedEffect()
    @Serializable @SerialName("audio") data class Audio(@SerialName("track_id") val trackId: String) : ObservedEffect()
    @Serializable @SerialName("subtitle") data class Subtitle(@SerialName("track_id") val trackId: String?) : ObservedEffect()
    @Serializable @SerialName("started") data class Started(val context: PlaybackContext, @SerialName("first_position") val firstPosition: ConfirmedPosition?) : ObservedEffect()
}
@Serializable data class CommandReceipt(val version: Int, @SerialName("operation_id") val operationId: WireUuid, val sequence: Long,
    @SerialName("accepted_at") val acceptedAt: String, @SerialName("expires_at") val expiresAt: String,
    val expected: ExpectedPlayback, val action: Action, val execution: Execution,
    @SerialName("execution_id") val executionId: WireUuid?, val observed: ObservedEffect?, val reason: String?)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class ConnectedServiceCapabilities(val version: Int, val contexts: List<ContextKind>, val actions: List<ActionKind>,
    @SerialName("target_state") val targetState: Boolean, @SerialName("command_lifecycle") val commandLifecycle: Boolean,
    val queue: Boolean, val transfer: Boolean, @SerialName("max_queue_entries") val maxQueueEntries: Int,
    @SerialName("max_event_page") val maxEventPage: Int, @SerialName("command_seconds") val commandSeconds: Long,
    @SerialName("execution_seconds") val executionSeconds: Long,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("reliable_transfer_version") val reliableTransferVersion: Int? = null,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("playback_session_version") val playbackSessionVersion: Int? = null,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("native_observation_version") val nativeObservationVersion: Int? = null,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("passive_quiescence_version") val passiveQuiescenceVersion: Int? = null)
@Serializable data class ConnectSelection(@SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("selection_grant_id") val selectionGrantId: WireUuid, @SerialName("expected_revision") val expectedRevision: Long)
@Serializable data class ConnectedGrant(@SerialName("grant_id") val grantId: WireUuid, val revision: Long,
    @SerialName("selection_grant_id") val selectionGrantId: WireUuid, @SerialName("target_incarnation") val targetIncarnation: WireUuid,
    @SerialName("expires_at") val expiresAt: String, val actions: List<ActionKind>)
@Serializable sealed class PreparedPlayback {
    @Serializable @SerialName("ordinary") data class Ordinary(val binding: OrdinaryViewingBinding, @SerialName("initial_viewing_revision") val initialViewingRevision: Long,
        @SerialName("resume_position_ms") val resumePositionMs: Long) : PreparedPlayback()
    @Serializable @SerialName("finite_channel") data class FiniteChannel(@SerialName("mode_revision") val modeRevision: Long,
        @SerialName("session_revision") val sessionRevision: Long, val ticket: ChannelPlaybackTicket, @SerialName("initial_viewing_revision") val initialViewingRevision: Long,
        @SerialName("resume_position_ms") val resumePositionMs: Long) : PreparedPlayback()
    @Serializable @SerialName("personal_channel") data class PersonalChannel(@SerialName("mode_revision") val modeRevision: Long,
        @SerialName("session_revision") val sessionRevision: Long, val ticket: PersonalChannelPlaybackTicket, @SerialName("initial_viewing_revision") val initialViewingRevision: Long,
        @SerialName("resume_position_ms") val resumePositionMs: Long) : PreparedPlayback()
}
/** Decode-only fact for this phone slice: no authorization HTTP call or executable receiver adapter. */
@Serializable data class ExecutionPermit(@SerialName("execution_id") val executionId: WireUuid, @SerialName("operation_id") val operationId: WireUuid,
    @SerialName("expires_at") val expiresAt: String, val expected: ExpectedPlayback, val action: Action, val prepared: PreparedPlayback?)
@Serializable data class CommandDelivery(@SerialName("event_sequence") val eventSequence: Long, val receipt: CommandReceipt, @SerialName("payload_digest") val payloadDigest: String)
@Serializable data class CommandEventPage(val events: List<CommandDelivery>, @SerialName("next_sequence") val nextSequence: Long)
@Serializable data class AcknowledgeDelivery(@SerialName("payload_digest") val payloadDigest: String)
@Serializable data class AuthorizeCommand(@SerialName("payload_digest") val payloadDigest: String, val snapshot: ReceiverSnapshot)
@Serializable data class ObservedCommand(@SerialName("execution_id") val executionId: WireUuid,
    val progress: JsonElement? = null, val effect: ObservedEffect, val snapshot: ReceiverSnapshot)
@Serializable enum class FailureKind { @SerialName("before_effect") BeforeEffect, @SerialName("unknown") Unknown }
@Serializable data class ReportFailure(@SerialName("execution_id") val executionId: WireUuid, val kind: FailureKind)

/** Strict tagged variants and full fields; a client cannot decode personal into finite or ordinary. */
internal val connectedJson = Json { classDiscriminator = "kind"; encodeDefaults = true; explicitNulls = true; ignoreUnknownKeys = false }
