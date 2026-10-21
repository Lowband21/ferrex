package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.*
import kotlinx.serialization.json.*

@Serializable data class LiveTargetKey(@SerialName("server_id") val serverId: WireUuid,
    @SerialName("account_id") val accountId: WireUuid, @SerialName("client_device_id") val clientDeviceId: WireUuid)
@Serializable data class LiveTarget(val key: LiveTargetKey, val receiver: ReceiverPresence)
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class LivePlaybackState(val sequence: Long, val generation: Long, val context: PlaybackContext?,
    val state: RuntimeState, val position: ConfirmedPosition?, val volume: PlayerVolume?,
    @SerialName("audio_tracks") val audioTracks: List<Track>, @SerialName("subtitle_tracks") val subtitleTracks: List<Track>,
    @SerialName("selected_audio") val selectedAudio: String?, @SerialName("selected_subtitle") val selectedSubtitle: String?,
    val capabilities: ReceiverCapabilities,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val session: PlaybackSessionFence? = null,
    @EncodeDefault(EncodeDefault.Mode.NEVER) @SerialName("control_epoch") val controlEpoch: Long = 0,
    @EncodeDefault(EncodeDefault.Mode.NEVER) @SerialName("native_observation_revision") val nativeObservationRevision: Long? = null)

@OptIn(ExperimentalSerializationApi::class)
@Serializable @JsonClassDiscriminator("kind") sealed interface LiveControl {
    @Serializable @SerialName("play") data object Play : LiveControl
    @Serializable @SerialName("pause") data object Pause : LiveControl
    @Serializable @SerialName("stop") data object Stop : LiveControl
    @Serializable @SerialName("seek") data class Seek(val generation: Long, @SerialName("position_ms") val positionMs: Long) : LiveControl
    @Serializable @SerialName("set_volume") data class Volume(val level: Int) : LiveControl
    @Serializable @SerialName("set_muted") data class Muted(val muted: Boolean) : LiveControl
    @Serializable @SerialName("select_audio") data class Audio(val generation: Long, @SerialName("track_id") val trackId: String) : LiveControl
    @Serializable @SerialName("select_subtitle") data class Subtitle(val generation: Long, @SerialName("track_id") val trackId: String?) : LiveControl
}
@Serializable enum class LiveOutcome {
    @SerialName("observed") Observed, @SerialName("rejected") Rejected,
    @SerialName("expired") Expired, @SerialName("disconnected") Disconnected
}
@OptIn(ExperimentalSerializationApi::class)
@Serializable @JsonClassDiscriminator("type") sealed interface LiveClientMessage {
    @Serializable @SerialName("hello") data class Hello(val version: Int = 1, val platform: ReceiverPlatform, @SerialName("run_id") val runId: WireUuid) : LiveClientMessage
    @Serializable @SerialName("subscribe") data class Subscribe(val target: LiveTargetKey?) : LiveClientMessage
    @Serializable @SerialName("publish") data class Publish(val state: LivePlaybackState) : LiveClientMessage
    @Serializable @SerialName("control") data class Control(val id: WireUuid, val sequence: Long, val target: LiveTargetKey,
        val incarnation: WireUuid, val action: LiveControl,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val session: PlaybackSessionFence? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) @SerialName("control_epoch") val controlEpoch: Long = 0) : LiveClientMessage
    @Serializable @SerialName("result") data class Result(val id: WireUuid, val outcome: LiveOutcome,
        @SerialName("state_sequence") val stateSequence: Long?) : LiveClientMessage
    @Serializable @SerialName("ping") data object Ping : LiveClientMessage
}
@OptIn(ExperimentalSerializationApi::class)
@Serializable @JsonClassDiscriminator("type") sealed interface LiveServerMessage {
    @Serializable @SerialName("welcome") data class Welcome(val version: Int, @SerialName("connection_id") val connectionId: WireUuid,
        val target: LiveTarget, @SerialName("server_time") val serverTime: String) : LiveServerMessage
    @Serializable @SerialName("directory") data class Directory(val targets: List<LiveTarget>) : LiveServerMessage
    @Serializable @SerialName("state") data class State(val target: LiveTarget, val state: LivePlaybackState) : LiveServerMessage
    @Serializable @SerialName("execute") data class Execute(val id: WireUuid, @SerialName("controller_id") val controllerId: WireUuid,
        val incarnation: WireUuid, @SerialName("expires_at") val expiresAt: String, val action: LiveControl,
        @EncodeDefault(EncodeDefault.Mode.NEVER) val session: PlaybackSessionFence? = null,
        @EncodeDefault(EncodeDefault.Mode.NEVER) @SerialName("control_epoch") val controlEpoch: Long = 0) : LiveServerMessage
    @Serializable @SerialName("result") data class Result(val id: WireUuid, val outcome: LiveOutcome,
        @SerialName("state_sequence") val stateSequence: Long?) : LiveServerMessage
    @Serializable @SerialName("cancel") data class Cancel(val id: WireUuid) : LiveServerMessage
    @Serializable @SerialName("durable_changed") data object DurableChanged : LiveServerMessage
    @Serializable @SerialName("pong") data class Pong(@SerialName("server_time") val serverTime: String) : LiveServerMessage
    @Serializable @SerialName("replaced") data object Replaced : LiveServerMessage
}
// The live envelope uses `type`; shared connected-playback contexts and their
// nested canonical media keys retain the service's `kind` discriminator.
internal val liveJson = Json { encodeDefaults = true; ignoreUnknownKeys = false; classDiscriminator = "kind" }

internal fun CompanionCommand.live(generation: Long): LiveControl? = when (this) {
    CompanionCommand.Play -> LiveControl.Play
    CompanionCommand.Pause -> LiveControl.Pause
    CompanionCommand.Stop -> LiveControl.Stop
    is CompanionCommand.Seek -> LiveControl.Seek(generation, positionMillis)
    is CompanionCommand.Volume -> LiveControl.Volume((value * 1000).toInt())
    is CompanionCommand.Mute -> LiveControl.Muted(muted)
    is CompanionCommand.AudioTrack -> LiveControl.Audio(generation, id)
    is CompanionCommand.SubtitleTrack -> LiveControl.Subtitle(generation, id)
    else -> null
}
internal fun CompanionCommand.isOrdinaryControl() = live(1) != null
