package com.ferrex.android.core.browse

import org.junit.Assert.*
import org.junit.Test

class CollectionLayoutAnchorTest {
    @Test fun farOccurrenceSurvivesReorderedLayoutWithoutReusingIncompatibleRowPixels() {
        val keys = (0 until 10_000).map { "movie:$it" }.toMutableList().apply { add(400, "movie:8123#2") }
        val source = CollectionLayoutAnchor("movie:8123#2", 8123, 137)
        assertEquals(CollectionLayoutAnchor("movie:8123#2", 400, 0), source.forUnvisitedLayout(keys))
        // A retained mode remains independent when the new-mode seed is changed.
        assertEquals(137, source.offset)
        assertEquals("movie:8123#2", source.itemKey)
    }

    @Test fun removedOccurrenceFallsBackInsideCurrentMembershipAndEmptyMembershipHasNoAnchor() {
        val source = CollectionLayoutAnchor("removed", 900, 75)
        assertEquals(CollectionLayoutAnchor("episode:last", 1), source.forUnvisitedLayout(listOf("series:first", "episode:last")))
        assertNull(source.forUnvisitedLayout(emptyList()))
    }
}
