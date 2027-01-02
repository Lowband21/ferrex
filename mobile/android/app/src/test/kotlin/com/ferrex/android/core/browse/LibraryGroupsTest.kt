package com.ferrex.android.core.browse

import com.ferrex.android.ui.library.LibraryCursor
import org.junit.Assert.*
import org.junit.Test

class LibraryGroupsTest {
    @Test fun legacyAndMalformedHintsLeaveTheGridAlone() {
        fun read(vararg starts: Int) = LibraryGroups.create(BrowseSortField.ReleaseDate,
            starts.map { BrowseSortGroup(it, "2001") }, 3)
        assertNull(read())
        assertNull(read(1))
        assertNull(read(0, 3))
        assertNull(read(0, 1, 1))
        assertNull(read(0, 2, 1))
    }

    @Test fun nativeHandleCarriesPositionsThroughUncachedCards() {
        val request = scopedIndexRequest()
        val body = indexBody(indexResponse(indexBinding(), request)).decodeToString()
        fun decode(groups: String): LibraryCatalogIndex {
            val data = body.replaceFirst("\"data\":{", "\"data\":{\"sort_groups\":$groups,")
            return (decodeLibraryIndexAnswer(request, 200, null, data.encodeToByteArray()) as LibraryIndexResult.Success).value
        }
        val admitted = decode("""[{"start":0,"label":"B"},{"start":2,"label":"A"}]""")
        assertEquals(listOf(BrowseSortGroup(0, "B"), BrowseSortGroup(2, "A")), admitted.sortGroups)
        val malformed = decode("""[{"start":1,"label":"A"}]""")
        assertTrue(malformed.sortGroups.isEmpty())
        assertEquals(admitted.items, malformed.items)
    }

    @Test fun aSingleLargeGroupKeepsItsLabelAndScrubsByPosition() {
        val groups = requireNotNull(LibraryGroups.create(BrowseSortField.LastWatched,
            listOf(BrowseSortGroup(0, "Never")), 10_001))
        val cursor = LibraryCursor(groups)
        cursor.follow(groups.leading(0, 1, false), moving = true)
        val pulse = cursor.pulse
        cursor.follow(groups.destination(.5f), moving = true)
        assertEquals(5000, groups.memberAt(cursor.stop))
        assertEquals(0, cursor.active)
        assertEquals(10000, groups.leading(9980, 1, true))
        assertEquals(pulse, cursor.pulse)
    }

    @Test fun ordinaryPhoneMotionClearsTheJumpAndNeverStartsACardSweep() {
        val groups = requireNotNull(LibraryGroups.create(BrowseSortField.Title,
            listOf(BrowseSortGroup(0, "A"), BrowseSortGroup(3, "F")), 5))
        val cursor = LibraryCursor(groups)
        cursor.follow(0, moving = true, showPicker = false)
        assertEquals("A", cursor.toolbarLabel)
        assertNull(cursor.member(0))
        cursor.choose(0)
        assertNull(cursor.toolbarLabel)
        assertNotNull(cursor.member(0))
        val pulse = cursor.pulse
        cursor.follow(1, moving = true, showPicker = false)
        assertEquals("F", cursor.toolbarLabel)
        assertFalse(cursor.expanded)
        assertNull(cursor.member(3))
        assertNull(cursor.landing)
        assertEquals(pulse, cursor.pulse)
        cursor.close()
        assertNull(cursor.toolbarLabel)
        assertEquals(1, cursor.active)
    }

    @Test fun remoteStepsByRowOnlyWhenThereAreNoOtherGroups() {
        val groups = requireNotNull(LibraryGroups.create(BrowseSortField.LastWatched,
            listOf(BrowseSortGroup(0, "Never")), 9))
        val cursor = LibraryCursor(groups)
        cursor.remote = true
        cursor.choose(3)
        val pulse = cursor.pulse
        assertEquals(3, cursor.adjacent(4, forward = false))
        cursor.choose(cursor.adjacent(4, forward = true))
        assertEquals(7, cursor.stop)
        assertEquals(3, cursor.adjacent(4, forward = false))
        cursor.choose(cursor.adjacent(4, forward = true))
        assertEquals(8, cursor.stop)
        assertEquals(8, cursor.adjacent(4, forward = true))
        assertEquals(pulse, cursor.pulse)
    }

    @Test fun mixedRowBottomAndHeaderPositionsRespectAnExplicitJump() {
        val groups = requireNotNull(LibraryGroups.create(BrowseSortField.Rating,
            listOf(BrowseSortGroup(0, "9"), BrowseSortGroup(2, "8"), BrowseSortGroup(3, "7")), 4))
        assertEquals(0..1, groups.members(0))
        assertEquals(3..3, groups.members(2))
        assertEquals(0, groups.destination(-.1f))
        assertEquals(1, groups.destination(.5f))
        assertEquals(2, groups.destination(2f))
        assertEquals(0, groups.leading(0, 1, false))
        assertEquals(0, groups.leading(2, 1, false))
        assertEquals(1, groups.leading(2, 0, false))
        assertEquals(2, groups.leading(2, 1, true))
        val cursor = LibraryCursor(groups)
        cursor.choose(1)
        cursor.follow(0, moving = false)
        assertEquals(1, cursor.active)
        assertNotNull(cursor.member(2))
        assertNull(cursor.member(1))
        val first = cursor.pulse
        cursor.follow(1, moving = true)
        assertEquals(first, cursor.pulse)
        cursor.follow(0, moving = true)
        assertEquals(0, cursor.active)
        cursor.dragging = true
        cursor.close()
        assertTrue(cursor.expanded)
        cursor.dragging = false
        cursor.close()
        assertFalse(cursor.expanded)
        assertNull(cursor.member(0))
    }
}
