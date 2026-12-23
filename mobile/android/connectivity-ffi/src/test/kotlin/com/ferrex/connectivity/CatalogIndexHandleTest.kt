package com.ferrex.connectivity

import org.junit.Assert.*
import org.junit.Test

/** ferrex-client-core's catalog index, through the same generated JNA API as Android. */
class CatalogIndexHandleTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-%012x".format(n)

    /** `count` keys alternating movie and series, as the server serialises them. */
    private fun index(count: Int): ByteArray {
        val items = (0 until count).joinToString(",") {
            val kind = if (it % 2 == 0) "Movie" else "Series"
            """{"media_id":{"$kind":"${id(it + 1)}"},"library_id":"${id(0xa1)}"}"""
        }
        val movies = (0 until count step 2).toList()
        val series = (1 until count step 2).toList()
        return ("""{"status":"success","data":{"schema_version":1,"request_id":"${id(0xbeef)}",""" +
            """"stamp":{"account_id":"${id(0xacc)}","server_id":"${id(0x5e)}","policy_revision":1,""" +
            """"corpus_revision":2,"catalog_sequence":3,"watch_sequence":4},"items":[$items],""" +
            """"movies":[${movies.joinToString(",")}],"series":[${series.joinToString(",")}],""" +
            """"counts":{"movies":{"total":${movies.size},"matched":${movies.size}},""" +
            """"series":{"total":${series.size},"matched":${series.size}}},"complete":true,""" +
            """"normalized_query":null,"observation":null}}""").toByteArray()
    }

    @Test fun windowsCrossAtMost256Keys() {
        CatalogIndexHandle.decode(200.toUShort(), null, index(601)).use { handle ->
            val summary = handle.summary()
            assertEquals(601u, summary.total)
            assertEquals(id(0xbeef), summary.requestId)
            assertEquals(4L, summary.stamp.watchSequence)
            assertEquals(CatalogIndexCount(300uL, 300uL), summary.series)
            fun shape(offset: UInt, limit: UInt) = handle.window(offset, limit).let { Triple(it.offset, it.items.size, it.hasMore) }
            assertEquals(Triple(0u, 0, true), shape(0u, 0u))
            assertEquals(Triple(0u, 1, true), shape(0u, 1u))
            assertEquals(Triple(0u, 256, true), shape(0u, 256u))
            assertEquals(Triple(0u, 256, true), shape(0u, 257u))
            assertEquals(Triple(0u, 256, true), shape(0u, UInt.MAX_VALUE))
            assertEquals(Triple(512u, 89, false), shape(512u, 256u))
            assertEquals(Triple(601u, 0, false), shape(UInt.MAX_VALUE, UInt.MAX_VALUE))
            val read = generateSequence(handle.window(0u, 256u)) { window ->
                if (window.hasMore) handle.window(window.offset + window.items.size.toUInt(), 256u) else null
            }.flatMap { it.items }.toList()
            assertEquals(601, read.size)
            assertEquals(CatalogIndexItem(id(1), CatalogMediaKind.MOVIE, id(0xa1)), read.first())
            assertEquals(CatalogIndexItem(id(601), CatalogMediaKind.MOVIE, id(0xa1)), read.last())
            assertEquals(CatalogMediaKind.SERIES, read[1].kind)
        }
    }

    @Test fun capabilitiesDropWhatThisClientDoesNotOffer() {
        val body = ("""{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,""" +
            """"library_scoped_indices_v1":true,"supported_sorts":["rating","zz_new_sort","title"],""" +
            """"supported_filter_modes":["genres_any","zz_new_mode","media_type"],"max_members":250000}}""").toByteArray()
        // Known entries in this client's order; more members than an all-libraries answer may carry.
        assertEquals(
            CatalogIndexCapabilities(true, false, listOf(CatalogSort.TITLE, CatalogSort.RATING),
                listOf(CatalogFilterMode.MEDIA_TYPE, CatalogFilterMode.GENRES_ANY), 100_000u),
            decodeCatalogIndexCapabilities(200.toUShort(), null, body),
        )
        val missing = assertThrows(ResponseException.NotFound::class.java) {
            decodeCatalogIndexCapabilities(404.toUShort(), null, ByteArray(0))
        }
        assertNull(missing.code)
    }

    @Test fun aRequestBuiltInRustChecksItsAnswer() {
        val capabilities = decodeCatalogIndexCapabilities(200.toUShort(), null,
            ("""{"status":"success","data":{"schema_version":1,"all_libraries_v1":true,"library_scoped_indices_v1":true,""" +
                """"supported_sorts":["title"],"supported_filter_modes":["media_type"],"max_members":100000}}""").toByteArray())
        val query = CatalogIndexQuery(CatalogSort.TITLE, CatalogSortOrder.ASCENDING, emptyList(), emptyList(), null, null, null, null, null)
        val scope = CatalogIndexScope.Library(id(0xa1), CatalogMediaKind.MOVIE)
        fun answer(sort: String) = ("""{"status":"success","data":{"schema_version":1,"request_id":"${id(0xbeef)}",""" +
            """"stamp":{"account_id":"${id(0xacc)}","server_id":"${id(0x5e)}","policy_revision":1,"corpus_revision":2,""" +
            """"catalog_sequence":3,"watch_sequence":4},"items":[{"media_id":{"Movie":"${id(0x101)}"},"library_id":"${id(0xa1)}"}],""" +
            """"movies":[0],"series":[],"counts":{"movies":{"total":1,"matched":1},"series":{"total":0,"matched":0}},""" +
            """"complete":true,"normalized_query":{"expression":null,"filters":{"media_type":"movie","watch_status":null,""" +
            """"genres":[],"year_range":null,"rating_range":null,"resolution_range":null,"library_ids":["${id(0xa1)}"]},""" +
            """"sort":{"primary":"$sort","order":"ascending","secondary":null},"search":null},"observation":null}}""").toByteArray()
        CatalogIndexRequest(id(0xbeef), scope, query, capabilities, null).use { request ->
            assertEquals("/api/v1/libraries/indices/all", request.path())
            assertEquals(id(0xbeef), request.requestId())
            assertTrue(request.body().decodeToString().contains(""""library_id":"${id(0xa1)}""""))
            CatalogIndexHandle.decodeAnswer(request, 200.toUShort(), null, answer("title")).use { handle ->
                assertEquals(id(0x101), handle.window(0u, 256u).items.single().mediaId)
            }
            // Another query's echo: decode accepts it, the request's own check does not.
            CatalogIndexHandle.decode(200.toUShort(), null, answer("rating")).close()
            assertThrows(CatalogIndexAnswerException.Mismatch::class.java) {
                CatalogIndexHandle.decodeAnswer(request, 200.toUShort(), null, answer("rating"))
            }
            // Its refusals are decode's, inside Unusable.
            val refused = assertThrows(CatalogIndexAnswerException.Unusable::class.java) {
                CatalogIndexHandle.decodeAnswer(request, 403.toUShort(), null, ByteArray(0))
            }
            assertTrue(refused.error is ResponseException.Forbidden)
        }
        // A query the capabilities do not offer is never sent.
        assertThrows(CatalogIndexRequestException.Unsupported::class.java) {
            CatalogIndexRequest(id(0xbeef), scope, query.copy(genres = listOf("drama")), capabilities, null)
        }
    }

    @Test fun errorEnvelopesArriveTyped() {
        // The server's bytes, as its infra/errors.rs tests pin them.
        val preparing = """{"error":{"code":"catalog_index_preparing","message":"catalog_index_preparing","retry_after_seconds":1,"status":409}}""".toByteArray()
        val retry = assertThrows(ResponseException.Preparing::class.java) {
            CatalogIndexHandle.decode(409.toUShort(), "1", preparing)
        }
        assertEquals(1uL, retry.retryAfterSeconds)
        // Without the server's Retry-After it is not the preparing answer, and its token does not cross.
        val unhinted = assertThrows(ResponseException.Conflict::class.java) {
            CatalogIndexHandle.decode(409.toUShort(), null, preparing)
        }
        assertNull(unhinted.code)
        val changed = assertThrows(ResponseException.Conflict::class.java) {
            CatalogIndexHandle.decode(409.toUShort(), null, """{"error":{"message":"index_changed","status":409}}""".toByteArray())
        }
        assertEquals("index_changed", changed.code)
        val missing = assertThrows(ResponseException.NotFound::class.java) {
            CatalogIndexHandle.decode(404.toUShort(), null, "Media not found".toByteArray())
        }
        assertNull(missing.code)
        assertThrows(ResponseException.Malformed::class.java) {
            CatalogIndexHandle.decode(200.toUShort(), null, index(3).decodeToString().replace("Series", "Season").toByteArray())
        }
    }
}
