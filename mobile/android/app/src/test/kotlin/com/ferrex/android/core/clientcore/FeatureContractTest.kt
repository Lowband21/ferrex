package com.ferrex.android.core.clientcore

import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import com.ferrex.connectivity.FeatureGrant
import com.ferrex.connectivity.FeatureMethod
import com.ferrex.connectivity.ReferenceRequestHandle
import com.ferrex.connectivity.ResponseException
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
}
