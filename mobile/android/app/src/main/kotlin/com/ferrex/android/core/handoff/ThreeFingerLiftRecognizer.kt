package com.ferrex.android.core.handoff

import kotlin.math.hypot

/** Coordinates are local pixels; the Compose adapter supplies density-scaled thresholds. */
data class LiftPoint(val x: Float, val y: Float) {
    operator fun minus(other: LiftPoint) = LiftPoint(x - other.x, y - other.y)
    val distance: Float get() = hypot(x, y)
}
data class LiftRegion(val left: Float, val top: Float, val right: Float, val bottom: Float) {
    fun contains(point: LiftPoint) = point.x in left..right && point.y in top..bottom
}
data class LiftPointer(val id: Long, val position: LiftPoint)
data class LiftFrame(val timeMs: Long, val pointers: List<LiftPointer>, val consumed: Boolean = false)
data class LiftLanding(val id: String, val region: LiftRegion)
enum class LiftPhase { Idle, Gathering, Lifted, Aiming, Released, Cancelled }
data class LiftFeedback(
    val phase: LiftPhase = LiftPhase.Idle,
    val translation: LiftPoint = LiftPoint(0f, 0f),
    val landingId: String? = null,
)
data class LiftUpdate(val feedback: LiftFeedback, val consume: Boolean, val releasedLanding: String? = null)

/**
 * One command at most per pointer sequence. A third finger cannot upgrade a started scroll.
 * After the first lift, the landing is frozen; remaining fingers cannot retarget it.
 * Cancellation locks the sequence until every finger is up.
 */
class ThreeFingerLiftRecognizer(
    private val source: LiftRegion,
    private val landings: List<LiftLanding>,
    private val slop: Float,
    private val minimumTravel: Float,
    private val chordWindowMs: Long = 180,
) {
    private var ended = false
    private var firstTime = 0L
    private val starts = mutableMapOf<Long, LiftPoint>()
    private var ids = emptySet<Long>()
    private var origin = LiftPoint(0f, 0f)
    private var releasing = false
    private var frozenLanding: String? = null
    var feedback = LiftFeedback(); private set

    fun cancel(): LiftUpdate {
        feedback = feedback.copy(phase = LiftPhase.Cancelled, landingId = null)
        return LiftUpdate(feedback, ids.size == 3)
    }
    fun frame(frame: LiftFrame): LiftUpdate {
        if (ended) reset()
        val pointers = frame.pointers
        if (pointers.isEmpty()) ended = true
        if (feedback.phase == LiftPhase.Cancelled || feedback.phase == LiftPhase.Released) {
            if (pointers.isEmpty()) reset()
            return LiftUpdate(feedback, false)
        }
        if (feedback.phase == LiftPhase.Idle) {
            if (pointers.isEmpty()) return LiftUpdate(feedback, false)
            firstTime = frame.timeMs
            feedback = LiftFeedback(LiftPhase.Gathering)
        }
        if (feedback.phase == LiftPhase.Gathering) {
            if (pointers.isEmpty()) { reset(); return LiftUpdate(feedback, false) }
            if (frame.consumed || pointers.size > 3 || frame.timeMs - firstTime > chordWindowMs) return cancel()
            pointers.forEach { pointer ->
                if (!source.contains(pointer.position)) return cancel()
                val start = starts.getOrPut(pointer.id) { pointer.position }
                if ((pointer.position - start).distance > slop) return cancel()
            }
            // Any finger lifting while forming the chord abandons this sequence.
            if (starts.keys.any { id -> pointers.none { it.id == id } }) return cancel()
            if (pointers.size < 3) return LiftUpdate(feedback, false)
            ids = pointers.map { it.id }.toSet()
            origin = centroid(pointers)
            feedback = LiftFeedback(LiftPhase.Lifted)
            return LiftUpdate(feedback, true)
        }
        if (frame.consumed || pointers.any { it.id !in ids } || pointers.size > 3) return cancel()
        if (pointers.size < 3) {
            if (!releasing) {
                releasing = true
                frozenLanding = feedback.landingId
                if (frozenLanding == null) return cancel()
            }
            if (pointers.isEmpty()) {
                feedback = feedback.copy(phase = LiftPhase.Released)
                return LiftUpdate(feedback, true, frozenLanding)
            }
            return LiftUpdate(feedback, true)
        }
        if (releasing) return cancel() // lifted finger returning is a new gesture, not a retry
        val centre = centroid(pointers)
        val delta = centre - origin
        // All three fingers must move together, not independently stretch/rotate into a target.
        if (pointers.any { ((it.position - starts.getValue(it.id)) - delta).distance > slop * 2 }) return cancel()
        val landing = if (delta.distance >= minimumTravel) landings.firstOrNull { it.region.contains(centre) }?.id else null
        feedback = LiftFeedback(if (landing == null) LiftPhase.Lifted else LiftPhase.Aiming, delta, landing)
        return LiftUpdate(feedback, true)
    }
    private fun reset() {
        ended = false
        starts.clear(); ids = emptySet(); releasing = false; frozenLanding = null
        feedback = LiftFeedback()
    }
    private fun centroid(pointers: List<LiftPointer>) = LiftPoint(pointers.sumOf { it.position.x.toDouble() }.toFloat() / pointers.size, pointers.sumOf { it.position.y.toDouble() }.toFloat() / pointers.size)
}
