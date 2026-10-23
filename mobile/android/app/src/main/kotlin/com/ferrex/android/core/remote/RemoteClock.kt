package com.ferrex.android.core.remote

import kotlin.math.abs
import java.math.BigInteger
private fun Long.big()=BigInteger.valueOf(this)

/** Monotonic four-timestamp mapping. Output latency is measured separately on hardware. */
internal class RemoteClock {
    private data class Sample(val client: Long, val offset: Long, val rtt: Long)
    private val samples = ArrayDeque<Sample>()
    private var boot: Id? = null
    private var drift = BigInteger.ZERO
    fun reset(id: Id) { boot = id; samples.clear(); drift = BigInteger.ZERO }
    private fun best() = samples.minByOrNull { it.rtt }
    fun observe(id: Id, c0: Long, s1: Long, s2: Long, c3: Long) {
        if (id != boot) reset(id)
        if (minOf(c0,s1,s2,c3)<0 || c3<c0 || s2<s1) return
        val rtt = (c3-c0)-(s2-s1)
        if (rtt<0) return
        val offset=((s1.big()-c0.big()+s2.big()-c3.big())/2L.big()).toLong()
        val old = best()
        if (samples.size == 16) samples.removeFirst()
        samples.addLast(Sample(c0+(c3-c0)/2, offset, rtt))
        val next = best()
        if (old != null && next != null && next.client>old.client) drift += (((next.offset.big()-old.offset.big())*1_000_000L.big()/(next.client-old.client).big())-drift)/8L.big()
    }
    fun server(client: Long): Long? = best()?.let {
        if(client<0) return null
        (client.big()+it.offset.big()+(client.big()-it.client.big())*drift/1_000_000L.big())
            .coerceIn(BigInteger.ZERO,Long.MAX_VALUE.big()).toLong()
    }
    fun uncertainty(): Long = best()?.rtt?.let { it/2+it%2 } ?: Long.MAX_VALUE
    fun future(timeline: Timeline, now: Long): Timeline? {
        if (timeline.clock_id != boot) return null
        if(timeline.anchor_us>Long.MAX_VALUE.toULong() || timeline.position_us>Long.MAX_VALUE.toULong()) return null
        val anchor = try { Math.addExact(server(now) ?: return null,best()?.rtt ?: return null) } catch (_: ArithmeticException) { return null }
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
        if (uncertainty<0 || uncertainty>=15_000 || sample.anchor_us>Long.MAX_VALUE.toULong() || sample.position_us>Long.MAX_VALUE.toULong() || leader.anchor_us>Long.MAX_VALUE.toULong() || leader.position_us>Long.MAX_VALUE.toULong() || native.role != Role.Follower || native.rendering != expected || expected !in setOf(Rendering.Playing,Rendering.Paused) ||
            sample.clock_id != leader.clock_id || sample.rate_ppm != leader.rate_ppm ||
            abs(sample.position_us.toLong()-leader.positionAt(sample.anchor_us.toLong())) >= 15_000-uncertainty) { previous=null; return false }
        val old = previous; previous = sample
        return old != null && sample.anchor_us>old.anchor_us &&
            if (expected==Rendering.Paused) sample.position_us==old.position_us else sample.position_us>old.position_us
    }
}

/** Existing bounded correction policy; shared source-response fixtures cover actual gain. */
internal fun correctionRatePpm(errorUs: Long, nominalPpm: Int): Int {
    val magnitude=if(errorUs==Long.MIN_VALUE) Long.MAX_VALUE else abs(errorUs)
    if(magnitude<15_000) return nominalPpm
    val delta=magnitude.coerceIn(5_000,30_000)
    val adjustment=abs(nominalPpm.toLong())*delta*(if(errorUs<0) -1 else 1)/1_000_000
    return (nominalPpm.toLong()+adjustment).coerceIn(Int.MIN_VALUE.toLong(),Int.MAX_VALUE.toLong()).toInt()
}
