package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.CollectionAuthority
import org.junit.Assert.*
import org.junit.Test

class CollectionLayoutRetentionTest {
    private val authority = CollectionAuthority("http://server", "user", "login", "grant", 7)

    @Test fun evictionDropsBothModesOfOldestVisitAndKeepsCurrentVisitModesTogether() {
        val layouts = CollectionLayoutRetention<String>(authority, maxVisits = 2)
        layouts.put(authority, "inspection:a", CollectionViewMode.Wide, "a-wide")
        layouts.put(authority, "inspection:a", CollectionViewMode.Posters, "a-posters")
        layouts.put(authority, "preview:b", CollectionViewMode.Wide, "b-wide")
        layouts.put(authority, "preview:b", CollectionViewMode.Posters, "b-posters")
        assertEquals("a-wide", layouts.get(authority, "inspection:a", CollectionViewMode.Wide))
        layouts.put(authority, "inspection:c", CollectionViewMode.Wide, "c-wide")
        assertNull(layouts.get(authority, "preview:b", CollectionViewMode.Wide))
        assertNull(layouts.get(authority, "preview:b", CollectionViewMode.Posters))
        assertEquals("a-posters", layouts.get(authority, "inspection:a", CollectionViewMode.Posters))
        assertEquals("c-wide", layouts.get(authority, "inspection:c", CollectionViewMode.Wide))
        assertNull(layouts.get(authority, "preview:a", CollectionViewMode.Wide))
    }

    @Test fun revokedReplacementLoginOrGrantCannotReadWriteOrEvictAdmittedVisit() {
        val layouts = CollectionLayoutRetention<String>(authority, maxVisits = 1)
        layouts.put(authority, "inspection:a", CollectionViewMode.Wide, "admitted")
        listOf(null, authority.copy(sessionKey = "replacement"), authority.copy(contentAccessEpoch = 8),
            authority.copy(contentAccessKey = "replacement-grant")).forEach { stale ->
            assertNull(layouts.get(stale, "inspection:a", CollectionViewMode.Wide))
            assertFalse(layouts.put(stale, "inspection:b", CollectionViewMode.Posters, "foreign"))
        }
        assertEquals("admitted", layouts.get(authority, "inspection:a", CollectionViewMode.Wide))
        assertNull(CollectionLayoutRetention<String>(null).get(null, "inspection:a", CollectionViewMode.Wide))
    }
}
