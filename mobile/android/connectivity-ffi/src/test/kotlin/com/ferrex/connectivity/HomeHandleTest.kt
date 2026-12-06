package com.ferrex.connectivity

import org.junit.Assert.*
import org.junit.Test

/**
 * ferrex-client-core's Home through the same generated JNA API as Android: the read the server's capabilities
 * choose, then the answer's rows and channel lists, window by window. The bodies are the shapes the server's
 * handlers write (client-core's fixtures/home_* corpus holds the full renderings).
 */
class HomeHandleTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-%012x".format(n)
    private val descriptor = """{"version":1,"read_version":2,"layout_version":2,"summary_window_limit":20}"""

    /** The capabilities handler's answer. */
    private fun capabilities(channels: String = descriptor) = ("""{"status":"success","data":{""" +
        """"artwork":{"version":1,"source_metadata_version":1},"schema_version":1,"server_id":"${id(0x5e)}",""" +
        """"home":{"version":1,"channel_resume_version":1,"row_sources":{"version":1,"max_rows":34,""" +
        """"max_attached_collections":16,"channels":$channels}},"history":{"version":1,"import_version":1},""" +
        """"discovery_progress":null}}""").toByteArray()

    /** A source-aware Home: the Channels row first, then [rows] catalog rows of [items] movies each. */
    private fun home(rows: Int, items: Int, channels: Int): ByteArray {
        val channelIds = (0 until channels).joinToString(",") { "\"${id(0xc000 + it)}\"" }
        val channelsRow = """{"row_key":"channels","kind":"channels","title":"Channels","position":0,""" +
            """"pinned":false,"hidden":false,"state":"ready","items":[],"can_copy":false,""" +
            """"source":{"kind":"channels","version":1,"channel_ids":[$channelIds]}}"""
        val catalogRows = (0 until rows).map { row ->
            val rowItems = (0 until items).joinToString(",") { n ->
                val media = id(0x1000 * (row + 1) + n)
                """{"id":"movie:$media","media_id":{"Movie":"$media"},"media_type":"movie","title":"Movie $n",""" +
                    """"watch":{"state":"in_progress","progress":0.25},""" +
                    """"playback":{"target_media_id":"$media","target_media_type":"movie","hint":"resume"}}"""
            }
            """{"row_key":"row_$row","kind":"collection","title":"Row $row","position":${row + 1},"pinned":false,""" +
                """"hidden":false,"state":"ready","items":[$rowItems],"can_copy":true,""" +
                """"source":{"kind":"catalog","definition_revision":"lab-v1:row-$row"}}"""
        }
        val rowsJson = (listOf(channelsRow) + catalogRows).joinToString(",")
        return ("""{"status":"success","data":{"schema_version":2,"server_id":"${id(0x5e)}",""" +
            """"authority":{"policy_revision":7,"corpus_revision":11},"catalog_status":"ready",""" +
            """"catalog_revision":"lab-v1:catalog","layout_revision":4,"taste":{"supported":false,"enabled":false},""" +
            """"rows":[$rowsJson],"suggestions":{"version":1,"enrollment":"pending","recommended_row_keys":["row_0"]},""" +
            """"row_sources":{"version":1,"max_rows":34,"max_attached_collections":16,"channels":$descriptor},""" +
            """"channels_config_v1":{"state":"configured","config":{"version":1,"channel_ids":[$channelIds]}},""" +
            """"continue_channel_ids":["${id(0xc000)}"]}}""").toByteArray()
    }

    private fun sourceAwareRead() = requireNotNull(decodeHomeCapabilities(200.toUShort(), null, capabilities()).read)

    @Test fun capabilitiesChooseTheReadAndroidChooses() {
        val decoded = decodeHomeCapabilities(200.toUShort(), null, capabilities())
        assertEquals(id(0x5e), decoded.serverId)
        assertEquals(
            HomeRead("/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1", 2u, 1u, 20u),
            decoded.read,
        )
        // A channels descriptor with an unknown key is dropped, as HomeRowSourcesSerializer drops it.
        val unknown = """{"version":1,"read_version":2,"layout_version":2,"summary_window_limit":20,"added_later":1}"""
        assertEquals(
            HomeRead("/api/v1/home?include_hidden=true&limit=20", 1u, null, 20u),
            decodeHomeCapabilities(200.toUShort(), null, capabilities(unknown)).read,
        )
    }

    @Test fun rowsCrossWholeWithAtMost256Items() {
        HomeHandle.decode(sourceAwareRead(), 200.toUShort(), null, home(rows = 32, items = 20, channels = 300)).use { handle ->
            val summary = handle.summary()
            assertEquals(2u, summary.schemaVersion)
            assertEquals(id(0x5e), summary.serverId)
            assertEquals(11L, summary.corpusRevision)
            assertEquals(33u, summary.rowCount)
            assertEquals(640u, summary.itemCount)
            assertTrue(summary.channelsManageable)
            assertEquals(HomeChannelsConfig.Configured(300u), summary.channelsConfig)
            assertEquals(HomeSuggestions.V1(HomeEnrollment.PENDING, listOf("row_0")), summary.suggestions)
            val windows = generateSequence(handle.rows(0u, UInt.MAX_VALUE)) { window ->
                if (window.hasMore) handle.rows(window.offset + window.rows.size.toUInt(), UInt.MAX_VALUE) else null
            }.toList()
            // The Channels row and 12 rows of 20, then 12, then 8.
            assertEquals(
                listOf(Triple(0u, 13, 240), Triple(13u, 12, 240), Triple(25u, 8, 160)),
                windows.map { w -> Triple(w.offset, w.rows.size, w.rows.sumOf { it.items.size }) },
            )
            val rows = windows.flatMap { it.rows }
            assertEquals((0u until 33u).toList(), rows.map { it.position })
            assertEquals(HomeRowType.CHANNELS, rows[0].rowType)
            assertEquals(HomeRowSource.Channels(1u, 300u), rows[0].source)
            assertEquals(HomeRowSource.Catalog("lab-v1:row-0"), rows[1].source)
            val item = rows[1].items[0]
            assertEquals("movie:${id(0x1000)}", item.id)
            assertEquals(HomeMediaKind.MOVIE, item.mediaKind)
            assertEquals(HomeWatchStatus.IN_PROGRESS, item.watch?.status)
            assertEquals(HomeItemPlayback(id(0x1000), HomeMediaKind.MOVIE, HomePlayHint.RESUME), item.playback)
            val saved = handle.channelIds(HomeChannelList.SAVED, 0u, UInt.MAX_VALUE)
            assertEquals(Triple(300u, 256, true), Triple(saved.total, saved.channelIds.size, saved.hasMore))
            val rest = handle.channelIds(HomeChannelList.ROW, 256u, UInt.MAX_VALUE)
            assertEquals(id(0xc000 + 299), rest.channelIds.last())
            assertFalse(rest.hasMore)
            assertEquals(listOf(id(0xc000)), handle.channelIds(HomeChannelList.RESUME, 0u, 10u).channelIds)
        }
    }

    @Test fun refusalsAndMismatchesArriveTyped() {
        val read = sourceAwareRead()
        val changed = assertThrows(ResponseException.Conflict::class.java) {
            HomeHandle.decode(read, 409.toUShort(), null, """{"error":{"message":"home_authority_changed","status":409}}""".toByteArray())
        }
        assertEquals("home_authority_changed", changed.code)
        // A legacy answer does not answer the source-aware read.
        val legacy = home(1, 1, 1).decodeToString().replace(""""schema_version":2""", """"schema_version":1""")
        assertThrows(ResponseException.Malformed::class.java) {
            HomeHandle.decode(read, 200.toUShort(), null, legacy.toByteArray())
        }
        // An unknown row state fails the read, as Android's enum does.
        val state = home(1, 1, 1).decodeToString()
            .replace(""""state":"ready","items":[{""", """"state":"added_later","items":[{""")
        assertThrows(ResponseException.Malformed::class.java) {
            HomeHandle.decode(read, 200.toUShort(), null, state.toByteArray())
        }
    }
}
