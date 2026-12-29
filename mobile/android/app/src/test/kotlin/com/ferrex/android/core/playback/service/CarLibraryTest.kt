package com.ferrex.android.core.playback.service

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CarLibraryTest {
    @Test fun handlesOnlySelectIssuedEntriesInThisSession() {
        val first = CarHandles<String>(2)
        val own = first.offer("one")
        assertEquals("one", first.read(own))
        assertNull(first.read("one"))
        assertNull(CarHandles<String>().read(own))
        first.offer("two")
        val last = first.offer("three")
        assertNull(first.read(own))
        first.clear()
        assertNull(first.read(last))
    }

    @Test fun boundedWindowsCannotWrap() {
        assertEquals((0..4).toList(), carWindow(0, Int.MAX_VALUE, 5).toList())
        assertEquals(listOf(4), carWindow(2, 2, 5).toList())
        assertEquals(IntRange.EMPTY, carWindow(Int.MAX_VALUE, Int.MAX_VALUE, 50))
        assertEquals(IntRange.EMPTY, carWindow(-1, 8, 50))
        assertEquals(IntRange.EMPTY, carWindow(0, 0, 50))
    }
}
