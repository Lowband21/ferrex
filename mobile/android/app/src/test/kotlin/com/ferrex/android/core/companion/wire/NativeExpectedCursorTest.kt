package com.ferrex.android.core.companion.wire

import org.junit.Assert.*
import org.junit.Test

class NativeExpectedCursorTest {
    @Test fun nativeCanonicalCursorDoesNotOrderIndependentPublicationCountersButLegacyStillDoes() {
        val observed = snapshot().copy(sequence = 2, nativeObservationRevision = 41)
        assertTrue(observed.reachesExpectedCursor(10_000)); assertTrue(observed.advancesExpectedCursor(10_000))
        val legacy = observed.copy(nativeObservationRevision = null)
        assertFalse(legacy.reachesExpectedCursor(10_000)); assertFalse(legacy.advancesExpectedCursor(10_000))
        assertTrue(legacy.reachesExpectedCursor(2)); assertFalse(legacy.advancesExpectedCursor(2))
        assertTrue(legacy.advancesExpectedCursor(1))
        // A newer closure cannot stand in for its original legacy permit's cursor.
        assertFalse(legacy.copy(sequence = 100).reachesExpectedCursor(2, legacyCursor = 1))
        assertTrue(observed.reachesExpectedCursor(10_000, legacyCursor = 1))
    }
    @Test fun malformedNativeStampOrExpectedCursorCannotBypassAdmission() {
        val observed = snapshot().copy(nativeObservationRevision = 0)
        assertFalse(observed.reachesExpectedCursor(1)); assertFalse(observed.advancesExpectedCursor(1))
        assertFalse(observed.copy(nativeObservationRevision = 1).reachesExpectedCursor(0))
        assertFalse(observed.copy(nativeObservationRevision = 1).advancesExpectedCursor(-1))
    }
}
