package com.ferrex.android.core.remote

import com.ferrex.android.core.playback.PlaybackTrackPreferences
import com.ferrex.remote.core.*

/*
 * Android adopts ferrex-remote-core's generated bindings (com.ferrex.remote.core) as its
 * remote vocabulary. Rust decodes and encodes every frame, holds the roster, the clock
 * mapping, follower acquisition and intent deadlines, and derives session and phase
 * identities. What crosses, and how often. Costs are in JNA native calls, counted from
 * UniFFI 0.32's generated Kotlin: an object method clones its handle (1), every record,
 * Option, Vec, enum or string argument allocates a RustBuffer (1 each), the call itself
 * (1), and a returned buffer is freed (1); each call also builds a JNA Structure for its
 * status. Primitive arguments and results cost nothing extra.
 *  - Wire: each received frame crosses once (RemoteClientHandle.receive), a roster then in
 *    256-device pages, on OkHttp's reader thread; each sent frame crosses once
 *    (encodeRemoteClient) on the link's writer thread. None of it runs on the main looper.
 *  - Native samples (main looper, every 10 ms while shared, 250 ms otherwise): one
 *    RemoteClockHandle.sample of primitives maps the observation, the present and the
 *    request and judges the timeline against the published one: 3 calls per sample, the
 *    whole steady-state cost of a shared session. The adapter compares everything else
 *    in Kotlin; a DeviceState crosses only in a frame being sent or a consumed intent.
 *  - Following (seconds per Follow): one FollowHandle.advance per fresh sample, without its
 *    fence context, +4 calls; or, when no sample stepped for 10 ms, a timer step: estimate
 *    then advance, 8 calls. The learned Lead comes back with each step.
 *  - Clock: a Pong crosses once (observe) and a Ping once (its round trip), each at most
 *    4/s while following and every 5-15 s otherwise. The followed position on screen
 *    costs two crossings per UI refresh (4/s); a channel phase check one per command.
 *  - Intents: a wait crosses at submit, on Loading, at its Rust-owned deadline, on its
 *    terminal status and once per resend (at most 1/s for 10 s), never per tick.
 */

/** Serde's decode defaults for a session; generated records carry none. */
internal fun session(id: SessionId, ownerRev: OwnerRev, item: Item, rendering: Rendering, timeline: PlaybackTimeline,
    role: Role = Role.LEADER, queue: List<Item> = emptyList(), outputs: List<Output> = emptyList(),
    members: List<Member> = emptyList(), durationUs: ULong? = null, channel: ChannelSession? = null,
    trackIntent: TrackIntent? = null) = Session(false, trackIntent, id, ownerRev, item, rendering, role, timeline, queue, outputs, members, durationUs, channel)

internal fun deviceState(name: String, acceptsRemoteStart: Boolean, background: Boolean, volumePpm: UInt, session: Session?,
    lastIntents: List<Remembered> = emptyList()) = DeviceState(name, acceptsRemoteStart, background, volumePpm, session, lastIntents)

/** The name a chooser shows: the server's display name, else the device's own. */
internal val Device.shownName: String get() = displayName ?: state.name

/** Monotonic microseconds: saturate rather than wrap between u64 and Long. */
internal fun ULong.toLongUs(): Long = if (this > Long.MAX_VALUE.toULong()) Long.MAX_VALUE else toLong()
internal fun Long.toULongUs(): ULong = coerceAtLeast(0).toULong()

internal fun IntentOutcome.status(): Status = when (this) {
    IntentOutcome.Done -> Status.Done
    is IntentOutcome.Failed -> Status.Failed(reason)
}

internal fun TrackIntent.preferences() = PlaybackTrackPreferences(
    audioLanguage, subtitleLanguage, subtitleMode == SubtitleMode.OFF, subtitleMode.name.lowercase())
internal fun PlaybackTrackPreferences.intent() = TrackIntent(
    when (subtitleMode) { "on" -> SubtitleMode.ON; "off" -> SubtitleMode.OFF; else -> SubtitleMode.AUTO },
    portableTrackLanguage(audioLanguage), portableTrackLanguage(subtitleLanguage))
/** Native track labels are free text; the Rust codec accepts only portable tags, so an
 *  unportable label is left out rather than failing the whole State frame. */
private fun portableTrackLanguage(value: String?): String? = value?.trim()?.takeIf {
    it.isNotEmpty() && it.length <= 64 && it.all { c -> c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9' || c == '-' || c == '_' }
}

/** One boot's clock mapping, held in Rust; a new connection or boot is a new clock. */
internal class RemoteClock(private val context: RemoteContext, val boot: Uuid) : AutoCloseable {
    private val handle = RemoteClockHandle(context, boot)
    fun observe(c0: ULong, s1: ULong, s2: ULong, c3: Long) = handle.observe(context, boot, c0, s1, s2, c3.toULongUs())
    fun estimate(clientUs: Long): RemoteClockEstimate? = if (clientUs < 0) null else handle.estimate(context, clientUs.toULong())
    fun server(clientUs: Long): Long? = estimate(clientUs)?.serverUs?.toLongUs()
    /** A native sample's observation, the present and its request under one mapping, and
     *  whether its timeline (this boot, observed, [positionUs], [ratePpm]) has left
     *  [published], in one crossing of primitives. Rust judges both timelines on this boot,
     *  so a caller whose published timeline names another clock publishes regardless. */
    fun sample(sampledUs: Long, nowUs: Long, requestedUs: Long, positionUs: Long, ratePpm: Int,
        published: PlaybackTimeline?, shared: Boolean): RemoteSampleEstimate? =
        if (sampledUs < 0 || nowUs < 0 || requestedUs < 0) null
        else handle.sample(sampledUs.toULong(), nowUs.toULong(), requestedUs.toULong(), positionUs.toULongUs(), ratePpm,
            published?.anchorUs ?: 0uL, published?.positionUs ?: 0uL, published?.ratePpm ?: 0, shared)
    /** The round trip a Ping reports, as the desktop reports it (twice the uncertainty). */
    fun rttUs(): ULong? = estimate(0)?.uncertaintyUs?.let { if (it > ULong.MAX_VALUE / 2u) ULong.MAX_VALUE else it * 2u }
    override fun close() { handle.invalidate(); handle.close() }
}
