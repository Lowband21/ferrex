package com.ferrex.android.core.remote

import java.util.UUID
import kotlinx.serialization.*
import kotlinx.serialization.descriptors.*
import kotlinx.serialization.encoding.*
import kotlinx.serialization.json.*

/** Production wire model used directly by the fixture suites and future adapters. */
object RemoteWire {
    // Independent byte budget: oversized rosters need paging, never truncation.
    const val MAX_MESSAGE_BYTES = 64 * 1024 * 1024
 val json = Json { ignoreUnknownKeys = true; encodeDefaults = true } }
@Serializable @JvmInline value class Id(val value: String) { init { UUID.fromString(value) } }
@Serializable @JvmInline value class OwnerRev(val value: ULong)
@Serializable data class DeviceKey(val account_id: Id, val client_device_id: Id)
@Serializable enum class Kind { Video, Audio }
@Serializable enum class LinkRole { Controller, Output }
@Serializable enum class Role { Leader, Follower }
@Serializable enum class Rendering { Loading, Playing, Paused, Buffering }
@Serializable enum class Presence { Online, Reconnecting, Offline }
@Serializable enum class Start { Playing, Paused, Prepare }
@Serializable enum class Mode { Now, Next }
@Serializable enum class ErrorCode { ProtocolMismatch, InvalidData, Overflow, Replaced, Revoked, ServerRestarting, PingTimeout, ClientBye }
@Serializable data class Item(val id: Id, val kind: Kind)
@Serializable data class Caps(val video: Boolean, val audio: Boolean)
@Serializable data class Timeline(val clock_id: Id, val anchor_us: ULong, val position_us: ULong, val rate_ppm: Int)
@Serializable data class Output(val device: DeviceKey, val role: Role)
@Serializable data class Member(val user: Id, val role: Role)
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class Session(val id: Id, val owner_rev: OwnerRev, val item: Item, val rendering: Rendering,
    val timeline: Timeline, val role: Role = Role.Leader, val queue: List<Item> = emptyList(), val outputs: List<Output> = emptyList(), val members: List<Member> = emptyList(),
    @EncodeDefault(EncodeDefault.Mode.NEVER) val duration_us: ULong? = null,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val channel: ChannelSession? = null,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val track_intent: TrackIntent? = null) {
    init { require(queue.size <= 64 && outputs.size <= 2 && members.size <= 1) }
}
@Serializable enum class TrackSubtitleMode { @SerialName("auto") Auto, @SerialName("on") On, @SerialName("off") Off }
@Serializable data class TrackIntent(val subtitle_mode: TrackSubtitleMode,
    val audio_language: String? = null, val subtitle_language: String? = null)
internal fun TrackIntent.preferences() = com.ferrex.android.core.playback.PlaybackTrackPreferences(
    audio_language, subtitle_language, subtitle_mode == TrackSubtitleMode.Off, subtitle_mode.name.lowercase())
internal fun com.ferrex.android.core.playback.PlaybackTrackPreferences.intent() = TrackIntent(
    when (subtitleMode) { "on" -> TrackSubtitleMode.On; "off" -> TrackSubtitleMode.Off; else -> TrackSubtitleMode.Auto }, portableTrackLanguage(audioLanguage), portableTrackLanguage(subtitleLanguage))
private fun portableTrackLanguage(value: String?): String? = value?.trim()?.takeIf {
    it.isNotEmpty() && it.length <= 64 && it.all { c -> c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9' || c == '-' || c == '_' }
}
@Serializable data class IntentKey(val controller: DeviceKey, val id: Id)
@Serializable data class Remembered(val intent: IntentKey, val outcome: IntentOutcome)
@Serializable data class DeviceState(val name: String, val accepts_remote_start: Boolean, val background: Boolean,
    val volume_ppm: UInt, val session: Session?, val last_intents: List<Remembered> = emptyList()) {
    init { require(name.toByteArray().size <= 1024 && last_intents.size <= 64) }
}
@Serializable data class HelloPayload(val protocol: UShort, val run: Id, val roles: List<LinkRole>, val platform: String, val caps: Caps, val state: DeviceState) {
    init { require(roles.size <= 2 && platform.toByteArray().size <= 1024) }
}
@Serializable data class IntentPayload(val id: Id, val intent: Intent)
@Serializable data class PlayIntent(val to: DeviceKey, val item: Item, val from: From, val mode: Mode, val replace: Boolean)
@Serializable data class MoveIntent(val session: Id, val to: DeviceKey, val replace: Boolean)
@Serializable data class Control(val session: Id, val action: Action)
@Serializable data class VolumeIntent(val to: DeviceKey, val ppm: UInt)
@Serializable data class Seek(val item: Id, val us: ULong)
@Serializable data class Next(val from_item: Id)
@Serializable data class At(val us: ULong)
@Serializable data class ResultPayload(val command: Id, val result: CommandResult)
@Serializable data class Detail(val detail: String) { init { require(detail.toByteArray().size <= 1024) } }
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class PingPayload(val c0: ULong, @EncodeDefault(EncodeDefault.Mode.NEVER) val rtt_us: ULong? = null)
@Serializable data class WelcomePayload(val you: DeviceKey, val boot_id: Id, val server_us: ULong)
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class Device(val key: DeviceKey, val presence: Presence, val caps: Caps, val state: DeviceState,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val display_name: String? = null, val platform: String = "desktop",
    @EncodeDefault(EncodeDefault.Mode.NEVER) val last_seen_unix_ms: ULong? = null) {
    val displayName get() = display_name ?: state.name
}
@Serializable enum class ChannelKind { Finite, Personal }
@Serializable data class ChannelSession(val channel_id: Id, val kind: ChannelKind, val title: String)
@Serializable data class ExitChannel(val session: Id, val channel: ChannelSession)
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class LoadChannel(val session: Id, val owner_rev: OwnerRev, val channel: ChannelSession, val start: Start,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val track_intent: TrackIntent? = null)
@Serializable data class RosterPayload(val boot_id: Id, val rev: ULong, val devices: List<Device>)
@Serializable data class CommandPayload(val id: Id, val intent: IntentKey?, val body: CommandBody)
@OptIn(ExperimentalSerializationApi::class)
@Serializable data class Load(val session: Id, val owner_rev: OwnerRev, val item: Item, val from: From,
    val start: Start, val queue: List<Item>, val role: Role = Role.Leader, val leader: DeviceKey? = null, val timeline: Timeline? = null,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val track_intent: TrackIntent? = null) { init { require(queue.size <= 64) } }
@Serializable data class QueueNext(val session: Id, val item: Item)
@Serializable data class SetVolume(val ppm: UInt)
@Serializable data class Release(val session: Id, val below_rev: OwnerRev)
/** In-place ownership only: never seek, reload, restart or restore old state. */
@Serializable data class Adopt(val session: Id, val owner_rev: OwnerRev, val item: Item)
@Serializable data class Follow(val session: Id, val item: Item, val timeline: Timeline)
@Serializable data class Discard(val session: Id, val item: Item)
@Serializable data class IntentStatusPayload(val id: Id, val status: Status)
@Serializable data class Confirm(val replacing: Id)
@Serializable data class Failed(val reason: FailedReason)
@Serializable data class PongPayload(val c0: ULong, val s1: ULong, val s2: ULong)
@Serializable data class ErrorPayload(val code: ErrorCode)

/** Serde's externally tagged representation. Unknown variants are explicit decode failures. */
abstract class External<T>(name: String) : KSerializer<T> {
    override val descriptor: SerialDescriptor = buildClassSerialDescriptor(name)
    protected inline fun <reified P> read(value: JsonElement): P = RemoteWire.json.decodeFromJsonElement(value)
    protected inline fun <reified P> body(value: P): JsonElement = RemoteWire.json.encodeToJsonElement(value)
    protected fun unit(value: JsonElement) { require(value == JsonNull) }
    protected fun tagged(name: String, payload: JsonElement? = null): JsonElement =
        if (payload == null) JsonPrimitive(name) else buildJsonObject { put(name, payload) }
    abstract fun readTag(name: String, payload: JsonElement): T
    abstract fun writeTag(value: T): JsonElement
    override fun deserialize(decoder: Decoder): T {
        val value = (decoder as JsonDecoder).decodeJsonElement()
        return when (value) {
            is JsonPrimitive -> { require(value.isString); readTag(value.content, JsonNull) }
            is JsonObject -> { require(value.size == 1); value.entries.single().let { readTag(it.key, it.value) } }
            else -> throw SerializationException("Expected externally tagged variant")
        }
    }
    override fun serialize(encoder: Encoder, value: T) = (encoder as JsonEncoder).encodeJsonElement(writeTag(value))
}

@Serializable(with = FailedReasonSerializer::class)
sealed interface FailedReason {
    data object DeviceOffline : FailedReason
    data object NotAccepting : FailedReason
    data object NotCapable : FailedReason
    data object SessionGone : FailedReason
    data object ItemMismatch : FailedReason
    data class LoadFailed(val value: com.ferrex.android.core.remote.Detail) : FailedReason
    data object Timeout : FailedReason
    data object Superseded : FailedReason
}
object FailedReasonSerializer : External<FailedReason>("FailedReason") {
    override fun readTag(name: String, payload: JsonElement): FailedReason = when (name) {
        "DeviceOffline" -> { unit(payload); FailedReason.DeviceOffline }
        "NotAccepting" -> { unit(payload); FailedReason.NotAccepting }
        "NotCapable" -> { unit(payload); FailedReason.NotCapable }
        "SessionGone" -> { unit(payload); FailedReason.SessionGone }
        "ItemMismatch" -> { unit(payload); FailedReason.ItemMismatch }
        "LoadFailed" -> FailedReason.LoadFailed(read(payload))
        "Timeout" -> { unit(payload); FailedReason.Timeout }
        "Superseded" -> { unit(payload); FailedReason.Superseded }
        else -> throw SerializationException("Unrecognized FailedReason: $name")
    }
    override fun writeTag(value: FailedReason): JsonElement = when (value) {
        FailedReason.DeviceOffline -> tagged("DeviceOffline")
        FailedReason.NotAccepting -> tagged("NotAccepting")
        FailedReason.NotCapable -> tagged("NotCapable")
        FailedReason.SessionGone -> tagged("SessionGone")
        FailedReason.ItemMismatch -> tagged("ItemMismatch")
        is FailedReason.LoadFailed -> tagged("LoadFailed", body(value.value))
        FailedReason.Timeout -> tagged("Timeout")
        FailedReason.Superseded -> tagged("Superseded")
    }
}

@Serializable(with = IntentOutcomeSerializer::class)
sealed interface IntentOutcome {
    data object Done : IntentOutcome
    data class Failed(val value: com.ferrex.android.core.remote.Failed) : IntentOutcome
}
object IntentOutcomeSerializer : External<IntentOutcome>("IntentOutcome") {
    override fun readTag(name: String, payload: JsonElement): IntentOutcome = when (name) {
        "Done" -> { unit(payload); IntentOutcome.Done }
        "Failed" -> IntentOutcome.Failed(read(payload))
        else -> throw SerializationException("Unrecognized IntentOutcome: $name")
    }
    override fun writeTag(value: IntentOutcome): JsonElement = when (value) {
        IntentOutcome.Done -> tagged("Done")
        is IntentOutcome.Failed -> tagged("Failed", body(value.value))
    }
}

@Serializable(with = StatusSerializer::class)
sealed interface Status {
    data object Accepted : Status
    data class Confirm(val value: com.ferrex.android.core.remote.Confirm) : Status
    data object Done : Status
    data class Failed(val value: com.ferrex.android.core.remote.Failed) : Status
}
object StatusSerializer : External<Status>("Status") {
    override fun readTag(name: String, payload: JsonElement): Status = when (name) {
        "Accepted" -> { unit(payload); Status.Accepted }
        "Confirm" -> Status.Confirm(read(payload))
        "Done" -> { unit(payload); Status.Done }
        "Failed" -> Status.Failed(read(payload))
        else -> throw SerializationException("Unrecognized Status: $name")
    }
    override fun writeTag(value: Status): JsonElement = when (value) {
        Status.Accepted -> tagged("Accepted")
        is Status.Confirm -> tagged("Confirm", body(value.value))
        Status.Done -> tagged("Done")
        is Status.Failed -> tagged("Failed", body(value.value))
    }
}

@Serializable(with = FromSerializer::class)
sealed interface From {
    data object Start : From
    data class At(val value: com.ferrex.android.core.remote.At) : From
}
object FromSerializer : External<From>("From") {
    override fun readTag(name: String, payload: JsonElement): From = when (name) {
        "Start" -> { unit(payload); From.Start }
        "At" -> From.At(read(payload))
        else -> throw SerializationException("Unrecognized From: $name")
    }
    override fun writeTag(value: From): JsonElement = when (value) {
        From.Start -> tagged("Start")
        is From.At -> tagged("At", body(value.value))
    }
}

@Serializable(with = ActionSerializer::class)
sealed interface Action {
    data object Play : Action
    data object Pause : Action
    data class Seek(val value: com.ferrex.android.core.remote.Seek) : Action
    data class Next(val value: com.ferrex.android.core.remote.Next) : Action
}
object ActionSerializer : External<Action>("Action") {
    override fun readTag(name: String, payload: JsonElement): Action = when (name) {
        "Play" -> { unit(payload); Action.Play }
        "Pause" -> { unit(payload); Action.Pause }
        "Seek" -> Action.Seek(read(payload))
        "Next" -> Action.Next(read(payload))
        else -> throw SerializationException("Unrecognized Action: $name")
    }
    override fun writeTag(value: Action): JsonElement = when (value) {
        Action.Play -> tagged("Play")
        Action.Pause -> tagged("Pause")
        is Action.Seek -> tagged("Seek", body(value.value))
        is Action.Next -> tagged("Next", body(value.value))
    }
}

@Serializable(with = IntentSerializer::class)
sealed interface Intent {
    data class Play(val value: com.ferrex.android.core.remote.PlayIntent) : Intent
    data class Control(val value: com.ferrex.android.core.remote.Control) : Intent
    data class Volume(val value: com.ferrex.android.core.remote.VolumeIntent) : Intent
    data class Move(val value: com.ferrex.android.core.remote.MoveIntent) : Intent
}
object IntentSerializer : External<Intent>("Intent") {
    override fun readTag(name: String, payload: JsonElement): Intent = when (name) {
        "Play" -> Intent.Play(read(payload))
        "Control" -> Intent.Control(read(payload))
        "Volume" -> Intent.Volume(read(payload))
        "Move" -> Intent.Move(read(payload))
        else -> throw SerializationException("Unrecognized Intent: $name")
    }
    override fun writeTag(value: Intent): JsonElement = when (value) {
        is Intent.Play -> tagged("Play", body(value.value))
        is Intent.Control -> tagged("Control", body(value.value))
        is Intent.Volume -> tagged("Volume", body(value.value))
        is Intent.Move -> tagged("Move", body(value.value))
    }
}

@Serializable(with = CommandResultSerializer::class)
sealed interface CommandResult {
    data object Ok : CommandResult
    data class Err(val value: com.ferrex.android.core.remote.Detail) : CommandResult
}
object CommandResultSerializer : External<CommandResult>("CommandResult") {
    override fun readTag(name: String, payload: JsonElement): CommandResult = when (name) {
        "Ok" -> { unit(payload); CommandResult.Ok }
        "Err" -> CommandResult.Err(read(payload))
        else -> throw SerializationException("Unrecognized CommandResult: $name")
    }
    override fun writeTag(value: CommandResult): JsonElement = when (value) {
        CommandResult.Ok -> tagged("Ok")
        is CommandResult.Err -> tagged("Err", body(value.value))
    }
}

@Serializable(with = CommandBodySerializer::class)
sealed interface CommandBody {
    data class Load(val value: com.ferrex.android.core.remote.Load) : CommandBody
    data class Control(val value: com.ferrex.android.core.remote.Control) : CommandBody
    data class Volume(val value: com.ferrex.android.core.remote.SetVolume) : CommandBody
    data class QueueNext(val value: com.ferrex.android.core.remote.QueueNext) : CommandBody
    data class Release(val value: com.ferrex.android.core.remote.Release) : CommandBody
    data class Adopt(val value: com.ferrex.android.core.remote.Adopt) : CommandBody
    data class Follow(val value: com.ferrex.android.core.remote.Follow) : CommandBody
    data class Discard(val value: com.ferrex.android.core.remote.Discard) : CommandBody
    data class ExitChannel(val value: com.ferrex.android.core.remote.ExitChannel) : CommandBody
    data class LoadChannel(val value: com.ferrex.android.core.remote.LoadChannel) : CommandBody
}
object CommandBodySerializer : External<CommandBody>("CommandBody") {
    override fun readTag(name: String, payload: JsonElement): CommandBody = when (name) {
        "Load" -> CommandBody.Load(read(payload))
        "Control" -> CommandBody.Control(read(payload))
        "Volume" -> CommandBody.Volume(read(payload))
        "QueueNext" -> CommandBody.QueueNext(read(payload))
        "Release" -> CommandBody.Release(read(payload))
        "Adopt" -> CommandBody.Adopt(read(payload))
        "Follow" -> CommandBody.Follow(read(payload))
        "Discard" -> CommandBody.Discard(read(payload))
        "ExitChannel" -> CommandBody.ExitChannel(read(payload))
        "LoadChannel" -> CommandBody.LoadChannel(read(payload))
        else -> throw SerializationException("Unrecognized CommandBody: $name")
    }
    override fun writeTag(value: CommandBody): JsonElement = when (value) {
        is CommandBody.Load -> tagged("Load", body(value.value))
        is CommandBody.Control -> tagged("Control", body(value.value))
        is CommandBody.Volume -> tagged("Volume", body(value.value))
        is CommandBody.QueueNext -> tagged("QueueNext", body(value.value))
        is CommandBody.Release -> tagged("Release", body(value.value))
        is CommandBody.Adopt -> tagged("Adopt", body(value.value))
        is CommandBody.Follow -> tagged("Follow", body(value.value))
        is CommandBody.Discard -> tagged("Discard", body(value.value))
        is CommandBody.ExitChannel -> tagged("ExitChannel", body(value.value))
        is CommandBody.LoadChannel -> tagged("LoadChannel", body(value.value))
    }
}

@Serializable(with = ClientFrameSerializer::class)
sealed interface ClientFrame {
    data class Hello(val value: com.ferrex.android.core.remote.HelloPayload) : ClientFrame
    data class State(val value: com.ferrex.android.core.remote.DeviceState) : ClientFrame
    data class Intent(val value: com.ferrex.android.core.remote.IntentPayload) : ClientFrame
    data class Result(val value: com.ferrex.android.core.remote.ResultPayload) : ClientFrame
    data class Ping(val value: com.ferrex.android.core.remote.PingPayload) : ClientFrame
    data object Bye : ClientFrame
}
object ClientFrameSerializer : External<ClientFrame>("ClientFrame") {
    override fun readTag(name: String, payload: JsonElement): ClientFrame = when (name) {
        "Hello" -> ClientFrame.Hello(read(payload))
        "State" -> ClientFrame.State(read(payload))
        "Intent" -> ClientFrame.Intent(read(payload))
        "Result" -> ClientFrame.Result(read(payload))
        "Ping" -> ClientFrame.Ping(read(payload))
        "Bye" -> { unit(payload); ClientFrame.Bye }
        else -> throw SerializationException("Unrecognized ClientFrame: $name")
    }
    override fun writeTag(value: ClientFrame): JsonElement = when (value) {
        is ClientFrame.Hello -> tagged("Hello", body(value.value))
        is ClientFrame.State -> tagged("State", body(value.value))
        is ClientFrame.Intent -> tagged("Intent", body(value.value))
        is ClientFrame.Result -> tagged("Result", body(value.value))
        is ClientFrame.Ping -> tagged("Ping", body(value.value))
        ClientFrame.Bye -> tagged("Bye")
    }
}

@Serializable(with = ServerFrameSerializer::class)
sealed interface ServerFrame {
    data class Welcome(val value: com.ferrex.android.core.remote.WelcomePayload) : ServerFrame
    data class Roster(val value: com.ferrex.android.core.remote.RosterPayload) : ServerFrame
    data class Command(val value: com.ferrex.android.core.remote.CommandPayload) : ServerFrame
    data class IntentStatus(val value: com.ferrex.android.core.remote.IntentStatusPayload) : ServerFrame
    data class Pong(val value: com.ferrex.android.core.remote.PongPayload) : ServerFrame
    data class Error(val value: com.ferrex.android.core.remote.ErrorPayload) : ServerFrame
}
object ServerFrameSerializer : External<ServerFrame>("ServerFrame") {
    override fun readTag(name: String, payload: JsonElement): ServerFrame = when (name) {
        "Welcome" -> ServerFrame.Welcome(read(payload))
        "Roster" -> ServerFrame.Roster(read(payload))
        "Command" -> ServerFrame.Command(read(payload))
        "IntentStatus" -> ServerFrame.IntentStatus(read(payload))
        "Pong" -> ServerFrame.Pong(read(payload))
        "Error" -> ServerFrame.Error(read(payload))
        else -> throw SerializationException("Unrecognized ServerFrame: $name")
    }
    override fun writeTag(value: ServerFrame): JsonElement = when (value) {
        is ServerFrame.Welcome -> tagged("Welcome", body(value.value))
        is ServerFrame.Roster -> tagged("Roster", body(value.value))
        is ServerFrame.Command -> tagged("Command", body(value.value))
        is ServerFrame.IntentStatus -> tagged("IntentStatus", body(value.value))
        is ServerFrame.Pong -> tagged("Pong", body(value.value))
        is ServerFrame.Error -> tagged("Error", body(value.value))
    }
}
