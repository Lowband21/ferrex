package com.ferrex.android.core.remote

import com.ferrex.remote.core.*
import java.util.UUID
import kotlin.math.abs

/** A local, foreground player the paired controller may operate. A private
 * title, artwork, durable ID and lease are never part of the remote protocol.
 * Only decoded observations acknowledge commands. */
internal class CatalogOutput(
    video: Boolean,
    val observe: () -> Facts?,
    private val play: (Boolean) -> Boolean,
    private val seek: (Long) -> Boolean,
    private val volume: (Float) -> Unit,
    val revoke: () -> Unit,
    val target: PartyTarget? = null,
    val ticket: Any? = null,
    private val speed: (Float) -> Unit = {},
    private val muted: (Boolean) -> Unit = {},
    private val pace: (Int) -> Unit = {},
    val finishVideo: () -> Unit = {},
) {
    fun releaseParty(pause: Boolean) {
        muted(false)
        speed(1f)
        pace(0)
        if (pause) play(false)
    }

    fun follow(actions: List<Act>, current: () -> Boolean) {
        for (action in actions) {
            if (!current()) break
            when (action) {
                Act.Mute -> muted(true)
                Act.Unmute -> muted(false)
                Act.Play -> play(true)
                Act.Pause -> play(false)
                is Act.Seek -> seek(action.positionUs.toLongUs() / 1000L)
                is Act.Rate -> speed(action.ppm / 1_000_000f)
                is Act.Pace -> pace(action.ppm)
                is Act.Done -> Unit
            }
        }
    }

    private val sessionId = UUID.randomUUID().toString()
    private val item = Item(UUID.randomUUID().toString(), if (video) Kind.VIDEO else Kind.AUDIO)

    class Facts(val rendering: Rendering, val positionMs: Long, val durationMs: Long?, val gain: Float,
                val speed: Float = 1f, val bufferedMs: Long? = null)

    fun current(clock: Uuid, atUs: ULong, sample: Facts): Session {
        val position = sample.positionMs.coerceIn(0, Long.MAX_VALUE / 1000).toULong() * 1000uL
        val duration = sample.durationMs?.takeIf { it in 1..(Long.MAX_VALUE / 1000) }?.toULong()?.times(1000uL)
        val rate = if (sample.rendering == Rendering.PLAYING) 1_000_000 else 0
        return session(sessionId, 1uL, item, sample.rendering,
            PlaybackTimeline(clock, atUs, position, rate), durationUs = duration).copy(controlOnly = true)
    }

    fun apply(body: CommandBody): Boolean {
        val sample = observe() ?: return false
        if (body is CommandBody.Volume && body.ppm <= 1_000_000u) {
            volume(body.ppm.toFloat() / 1_000_000)
            return true
        }
        if (body !is CommandBody.Control || body.session != sessionId) return false
        return when (val action = body.action) {
            Action.Play -> play(true)
            Action.Pause -> play(false)
            is Action.Seek -> action.item == item.id && sample.durationMs != null &&
                seek((action.us.toLongUs() / 1000).coerceAtMost((sample.durationMs - 1).coerceAtLeast(0)))
            is Action.Next -> false
        }
    }

    fun confirmed(body: CommandBody, sample: Facts): Boolean = when (body) {
        is CommandBody.Volume -> abs(sample.gain - body.ppm.toFloat() / 1_000_000) < 0.001f
        is CommandBody.Control -> body.session == sessionId && when (val action = body.action) {
            Action.Play -> sample.rendering == Rendering.PLAYING
            Action.Pause -> sample.rendering == Rendering.PAUSED
            is Action.Seek -> sample.durationMs != null && action.item == item.id &&
                sample.rendering in setOf(Rendering.PLAYING, Rendering.PAUSED) &&
                abs(sample.positionMs - (action.us.toLongUs() / 1000).coerceAtMost(sample.durationMs)) < 250
            is Action.Next -> false
        }
        else -> false
    }
}
