package com.ferrex.android.tv.ui

import androidx.compose.runtime.saveable.SaverScope
import org.junit.Assert.*
import org.junit.Test

class TvBrowseQueryFocusTest {
    private val footer = listOf("clear-filters", "cancel")
    private val verified = listOf("sort", "direction") + footer
    private val saveScope = object : SaverScope { override fun canBeSaved(value: Any) = true }

    @Test fun unavailableAutomaticFocusRemainsNavigableWithoutDiscardingUnfulfilledRestoration() {
        val focus = TvBrowseQueryFocus(pendingFocus = "sort")
        assertFalse(focus.observed("clear-filters")) // Native Dialog's automatic enabled fallback.
        assertEquals("clear-filters", focus.actual)
        assertNull(focus.lastFocused)
        assertNull(focus.admittedTarget(footer, waitingForCapabilities = true))
        assertEquals("sort", focus.pendingFocus)
        assertEquals("sort", focus.admittedTarget(verified, waitingForCapabilities = false))

        // A remote press navigates from actual Clear, superseding the old Sort intent.
        assertEquals("cancel", focus.move(footer, 1))
        assertTrue(focus.observed("cancel"))
        focus.requestFinished("cancel")
        assertNull(focus.admittedTarget(verified, waitingForCapabilities = false))
        assertEquals("cancel", focus.lastFocused) // Capability arrival cannot steal user focus.
        assertEquals("clear-filters", focus.move(footer, -1))
        assertTrue(focus.observed("clear-filters"))
        focus.requestFinished("clear-filters")
        assertEquals("clear-filters", focus.move(footer, -1)) // No second focus-gain event at edge.
        focus.requestFinished("clear-filters")
        assertEquals("cancel", focus.move(footer, 1))
    }

    @Test fun recreatedNestedTargetSurvivesAutomaticBackUntilCapabilitiesAdmitIt() {
        val original = TvBrowseQueryFocus()
        assertTrue(original.observed("sort-Popularity"))
        val saved = with(TvBrowseQueryFocus.Saver) { saveScope.save(original) }!!
        val restored = TvBrowseQueryFocus.Saver.restore(saved)!!
        assertNull(restored.actual) // New native view must report its own focus.
        assertFalse(restored.observed("disclosure-back"))
        assertEquals("sort-Popularity", restored.lastFocused)
        assertNull(restored.admittedTarget(listOf("disclosure-back", "back"), waitingForCapabilities = true))
        val ready = listOf("disclosure-back", "sort-Title", "sort-Popularity", "back")
        assertEquals("sort-Popularity", restored.admittedTarget(ready, waitingForCapabilities = false))
        assertTrue(restored.observed("sort-Popularity"))
        restored.requestFinished("sort-Popularity")

        restored.page("sort") // Nested Back requests its exact Overview disclosure.
        assertNull(restored.actual)
        assertFalse(restored.observed("clear-filters"))
        assertEquals("sort", restored.admittedTarget(verified, waitingForCapabilities = false))
        assertTrue(restored.observed("sort"))
        restored.requestFinished("sort")
    }
}
