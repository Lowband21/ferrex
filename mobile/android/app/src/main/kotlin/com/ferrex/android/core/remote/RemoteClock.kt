package com.ferrex.android.core.remote

import kotlin.math.abs

/** Monotonic four-timestamp mapping. Output latency is measured separately on hardware. */
internal class RemoteClock {
    private data class Sample(val client: Long, val offset: Long, val rtt: Long)
    private val samples = ArrayDeque<Sample>()
    private var boot: Id? = null
    private var drift = 0.0
    fun reset(id: Id) { boot = id; samples.clear(); drift = 0.0 }
    private fun best() = samples.minByOrNull { it.rtt }
    fun observe(id: Id, c0: Long, s1: Long, s2: Long, c3: Long) {
        if (id != boot) reset(id)
        val rtt = (c3-c0)-(s2-s1)
        if (c3<c0 || s2<s1 || rtt<0) return
        val old = best()
        if (samples.size == 16) samples.removeFirst()
        samples.addLast(Sample(c0+(c3-c0)/2, ((s1-c0)+(s2-c3))/2, rtt))
        val next = best()
        if (old != null && next != null && next.client>old.client) drift += (((next.offset-old.offset).toDouble()/(next.client-old.client))-drift)/8
    }
    fun server(client: Long): Long? = best()?.let { client + it.offset + ((client-it.client)*drift).toLong() }
    fun uncertainty(): Long = best()?.rtt?.let { (it+1)/2 } ?: Long.MAX_VALUE
    fun future(timeline: Timeline, now: Long): Timeline? {
        if (timeline.clock_id != boot) return null
        val anchor = (server(now) ?: return null)+(best()?.rtt ?: return null)
        return timeline.copy(anchor_us=anchor.toULong(), position_us=timeline.positionAt(anchor).toULong())
    }
}
internal fun Timeline.positionAt(now: Long): Long = (position_us.toDouble()+(now-anchor_us.toLong())*rate_ppm.toDouble()/1_000_000).toLong().coerceAtLeast(0)
internal fun publicationChanged(old: DeviceState, next: DeviceState, now: Long, shared: Boolean): Boolean {
    if (old.copy(session=null) != next.copy(session=null)) return true
    val a = old.session ?: return next.session != null
    val b = next.session ?: return true
    return a.copy(timeline=b.timeline) != b || a.timeline.clock_id != b.timeline.clock_id || a.timeline.rate_ppm != b.timeline.rate_ppm ||
        abs(a.timeline.positionAt(now)-b.timeline.positionAt(now)) >= if (shared) 15_000 else 500_000
}
internal class NativeAlignment {
    private var previous: Timeline? = null
    fun observe(leader: Timeline, expected: Rendering, native: Session, uncertainty: Long): Boolean {
        val sample = native.timeline
        if (native.role != Role.Follower || native.rendering != expected || expected !in setOf(Rendering.Playing,Rendering.Paused) ||
            sample.clock_id != leader.clock_id || sample.rate_ppm != leader.rate_ppm ||
            abs(sample.position_us.toLong()-leader.positionAt(sample.anchor_us.toLong())) >= 15_000-uncertainty) { previous=null; return false }
        val old = previous; previous = sample
        return old != null && sample.anchor_us>old.anchor_us &&
            if (expected==Rendering.Paused) sample.position_us==old.position_us else sample.position_us>old.position_us
    }
}
