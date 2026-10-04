package com.ferrex.android.core.handoff

import org.junit.Assert.*
import org.junit.Test

class ThreeFingerLiftRecognizerTest {
    private fun recognizer() = ThreeFingerLiftRecognizer(LiftRegion(0f, 200f, 300f, 500f), listOf(LiftLanding("now", LiftRegion(0f, 0f, 140f, 100f)), LiftLanding("next", LiftRegion(160f, 0f, 300f, 100f))), 12f, 80f)
    private fun points(y: Float, count: Int = 3, x: Float = 50f) = (0 until count).map { LiftPointer(it.toLong(), LiftPoint(x + it * 20, y)) }
    private fun arm(r: ThreeFingerLiftRecognizer) { r.frame(LiftFrame(0, points(300f, 1))); r.frame(LiftFrame(40, points(300f, 2))); assertEquals(LiftPhase.Lifted, r.frame(LiftFrame(80, points(300f))).feedback.phase) }
    @Test fun ordinaryScrollCannotBecomeThrowWhenThirdFingerArrives() {
        val r = recognizer(); r.frame(LiftFrame(0, points(300f, 1)))
        assertFalse(r.frame(LiftFrame(40, points(260f, 1))).consume)
        assertNull(r.frame(LiftFrame(80, points(80f))).releasedLanding)
        assertEquals(LiftPhase.Cancelled, r.feedback.phase)
    }
    @Test fun lateChordAndOutsideContactNeverArm() {
        val r = recognizer(); r.frame(LiftFrame(0, points(300f, 1)))
        assertEquals(LiftPhase.Cancelled, r.frame(LiftFrame(220, points(300f))).feedback.phase)
        assertEquals(LiftPhase.Cancelled, recognizer().frame(LiftFrame(0, points(100f))).feedback.phase)
    }
    @Test fun releaseRequiresAimedLandingAndAllFingersUpExactlyOnce() {
        val r = recognizer(); arm(r)
        assertEquals("now", r.frame(LiftFrame(120, points(70f))).feedback.landingId)
        assertNull(r.frame(LiftFrame(130, points(70f, 2))).releasedLanding)
        // Natural staggered lift freezes the destination; remaining fingers cannot change it.
        assertNull(r.frame(LiftFrame(140, points(70f, 1, 220f))).releasedLanding)
        assertEquals("now", r.frame(LiftFrame(150, emptyList())).releasedLanding)
        assertNull(r.frame(LiftFrame(160, emptyList())).releasedLanding)
    }
    @Test fun pullBackAndPrematureLiftCancelWithoutCommand() {
        val r = recognizer(); arm(r); r.frame(LiftFrame(120, points(70f)))
        r.frame(LiftFrame(140, points(300f)))
        assertNull(r.frame(LiftFrame(150, emptyList())).releasedLanding)
        assertEquals(LiftPhase.Cancelled, r.feedback.phase)
    }
    @Test fun fourthFingerConsumedInputAndSystemCancelNeverCommit() {
        for (kind in 0..2) {
            val r = recognizer(); arm(r); r.frame(LiftFrame(120, points(70f)))
            when (kind) { 0 -> r.frame(LiftFrame(130, points(70f, 4))); 1 -> r.frame(LiftFrame(130, points(70f), consumed = true)); else -> r.cancel() }
            assertNull(r.frame(LiftFrame(150, emptyList())).releasedLanding)
        }
    }
    @Test fun cancelledSequenceCanBeFollowedBySuccessfulThrow() {
        val r = recognizer(); arm(r); r.frame(LiftFrame(120, emptyList()))
        arm(r); r.frame(LiftFrame(120, points(70f)))
        assertEquals("now", r.frame(LiftFrame(150, emptyList())).releasedLanding)
    }
    @Test fun stretchingThreeFingersIsNotAThrow() {
        val r = recognizer(); arm(r)
        val stretched = points(70f).mapIndexed { i, p -> if (i == 0) p.copy(position = LiftPoint(p.position.x + 100, p.position.y)) else p }
        assertEquals(LiftPhase.Cancelled, r.frame(LiftFrame(120, stretched)).feedback.phase)
    }
}
