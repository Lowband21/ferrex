package com.ferrex.android.core.clientcore

import com.ferrex.connectivity.CatalogMediaKind
import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import com.ferrex.connectivity.DiscoverPoll
import com.ferrex.connectivity.DiscoverRequestHandle
import com.ferrex.connectivity.FeatureGrant
import com.ferrex.connectivity.FeatureMethod
import com.ferrex.connectivity.ReferenceRequestHandle
import com.ferrex.connectivity.ResponseException
import com.ferrex.connectivity.SearchQuery
import com.ferrex.connectivity.SearchRequestHandle
import com.ferrex.connectivity.SearchSection
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test

/** Server-rendered answers through the same generated bindings the mobile clients link. */
class FeatureContractTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-" + n.toString(16).padStart(12, '0')
    private val grant = FeatureGrant(id(0xacc), id(0x5e), 7, 11, listOf(id(0xa1), id(0xa2)))

    @Test fun referencesAreBoundToTheExactBatchAndGrant() {
        val bytes = ClientCoreCorpus.fixture("media_references", "visible_and_missing").bytes
        val items = listOf(
            ContentId(ContentKind.MOVIE, id(0x101)), ContentId(ContentKind.SERIES, id(0x202)),
            ContentId(ContentKind.SEASON, id(0x301)), ContentId(ContentKind.EPISODE, id(0x401)),
        )
        ReferenceRequestHandle(grant, id(0xbeef), items).use { batch ->
            assertEquals(FeatureMethod.POST, batch.request().method)
            val resolved = batch.decode(200u, null, bytes)
            assertEquals(items, resolved.map { it.item })
            assertNull(resolved.first().route)
            assertEquals(id(0x201), resolved[2].route?.seriesId)
            assertEquals(id(0x301), resolved[3].route?.seasonId)
        }
        ReferenceRequestHandle(grant.copy(permittedLibraries = listOf(id(0xa1))), id(0xbeef), items).use { batch ->
            assertThrows(ResponseException.Forbidden::class.java) { batch.decode(200u, null, bytes) }
        }
        ReferenceRequestHandle(grant, id(0xbeef), items.reversed()).use { batch ->
            assertThrows(ResponseException.Malformed::class.java) { batch.decode(200u, null, bytes) }
        }
    }

    @Test fun groupedSearchKeepsEpisodeEvidenceAndTextOffsets() {
        val bytes = ClientCoreCorpus.fixture("search", "series_matches").bytes
        val query = SearchQuery("the cafe no", CatalogMediaKind.SERIES, listOf(id(0xa2)), 1u, null)
        SearchRequestHandle(grant, query).use { search ->
            assertEquals("/api/v1/search", search.request().path)
            val page = search.decode(200u, null, bytes)
            assertEquals(2u, page.totalGroups)
            assertEquals("7b7d", page.nextCursor)
            val group = page.groups.single()
            assertEquals(SearchSection.TITLES, group.section)
            val child = group.episodes.single()
            assertEquals(group.parent.route.item.mediaId, child.route.seriesId)
            assertEquals(com.ferrex.android.core.search.titleHighlightRanges(child.title, query.text),
                child.highlights.map { it.start.toInt() until it.end.toInt() })
        }
        SearchRequestHandle(grant, query.copy(tab = CatalogMediaKind.MOVIE)).use { other ->
            assertThrows(ResponseException.Malformed::class.java) { other.decode(200u, null, bytes) }
        }
    }

    @Test fun discoveryAnswersRequireTheOriginalRunAndRequest() {
        val bytes = ClientCoreCorpus.fixture("discover", "suggestions").bytes
        val start = """{"status":"success","data":{"proposal_id":"${id(0x901)}","run_id":"${id(0x902)}"}}""".encodeToByteArray()
        DiscoverRequestHandle(grant, id(0xabc), "Winter series").use { request ->
            request.started(200u, null, start).use { run ->
                val result = run.decode(200u, null, bytes) as DiscoverPoll.Ready
                assertEquals(listOf("Series from 2021"), result.page.choices.single().facts)
                assertEquals("A wintry setting.", result.page.choices.single().interpretation)
                assertEquals("/api/v1/discovery/proposals/${id(0x901)}/cancel", run.cancel().path)
            }
        }
        DiscoverRequestHandle(grant, id(0xdef), "Winter series").use { stale ->
            stale.started(200u, null, start).use { other ->
                assertThrows(ResponseException.Malformed::class.java) { other.decode(200u, null, bytes) }
            }
        }
    }
}
