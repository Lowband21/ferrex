package com.ferrex.connectivity

import org.junit.Assert.*
import org.junit.Test

/**
 * ferrex-client-core's watch reads through the same generated JNA API as Android: one item's progress (including the
 * server's null percentage for a zero duration), a series' watch status window by window, and its next episode.
 */
class WatchReadTest {
    private val media = "00000000-0000-4000-8000-000000000401"

    private fun progress(fields: String) = """{"status":"success","data":{"media_id":"$media",$fields}}""".toByteArray()

    /** A series with one season of [episodes] episodes, the first two watched and the third half watched. */
    private fun series(tmdb: Long, episodes: Int, reason: String = "resume_in_progress"): ByteArray {
        val states = (1..episodes).joinToString(",") { n ->
            val state = when {
                n <= 2 -> """{"state":"completed"}"""
                n == 3 -> """{"state":"in_progress","progress":0.5}"""
                else -> """{"state":"unwatched"}"""
            }
            """"$n":$state"""
        }
        return ("""{"status":"success","data":{"tmdb_series_id":$tmdb,"total_episodes":$episodes,"watched":2,""" +
            """"in_progress":1,"seasons":{"1":{"key":{"tmdb_series_id":$tmdb,"season_number":1},"total":$episodes,""" +
            """"watched":2,"in_progress":1,"is_completed":false,"episodes":{$states}}},""" +
            """"next_episode":{"key":{"tmdb_series_id":$tmdb,"season_number":1,"episode_number":3},""" +
            """"playable_media_id":"$media","reason":"$reason"}}}""").toByteArray()
    }

    @Test fun progressDecodesAndTakesTheServersNullPercentage() {
        assertEquals(
            MediaProgress(1800f, 7200f, 25f, false),
            decodeMediaProgress(media, 200.toUShort(), null,
                progress(""""position":1800.0,"duration":7200.0,"percentage":25.0,"is_completed":false""")),
        )
        val unknown = decodeMediaProgress(media, 200.toUShort(), null,
            progress(""""position":30.0,"duration":0.0,"percentage":null,"is_completed":false"""))
        assertNull(requireNotNull(unknown).percentage)
        assertNull(decodeMediaProgress(media, 200.toUShort(), null, """{"status":"success","data":null}""".toByteArray()))
        assertThrows(ResponseException.Malformed::class.java) {
            decodeMediaProgress("00000000-0000-4000-8000-000000000999", 200.toUShort(), null,
                progress(""""position":1.0,"duration":2.0,"percentage":50.0,"is_completed":false"""))
        }
        val missing = assertThrows(ResponseException.NotFound::class.java) {
            decodeMediaProgress(media, 404.toUShort(), null, "Media not found".toByteArray())
        }
        assertNull(missing.code)
    }

    @Test fun seriesEpisodesCrossAtMost256AtATime() {
        SeriesWatchHandle.decode(95396uL, 200.toUShort(), null, series(95396, 300)).use { handle ->
            val summary = handle.summary()
            assertEquals(95396uL, summary.tmdbSeriesId)
            assertEquals(300u, summary.episodeCount)
            assertEquals(NextEpisodeHint(1u.toUShort(), 3u.toUShort(), media, NextEpisodeReason.RESUME_IN_PROGRESS), summary.nextEpisode)
            val first = handle.episodes(0u, UInt.MAX_VALUE)
            assertEquals(256, first.episodes.size)
            assertTrue(first.hasMore)
            assertEquals(SeriesEpisodeWatch(1u.toUShort(), 3u.toUShort(), SeriesEpisodeState.IN_PROGRESS, 0.5f), first.episodes[2])
            val rest = handle.episodes(256u, UInt.MAX_VALUE)
            assertEquals(44, rest.episodes.size)
            assertFalse(rest.hasMore)
            assertEquals(300.toUShort(), rest.episodes.last().episodeNumber)
            assertEquals(300u, handle.seasons(0u, 10u).seasons.first().episodeCount)
        }
        // An unknown reason reads as unknown, as Android keeps the string.
        SeriesWatchHandle.decode(95396uL, 200.toUShort(), null, series(95396, 3, "added_later")).use {
            assertEquals(NextEpisodeReason.UNKNOWN, it.summary().nextEpisode?.reason)
        }
        assertThrows(ResponseException.Malformed::class.java) {
            SeriesWatchHandle.decode(1uL, 200.toUShort(), null, series(95396, 3))
        }
    }

    @Test fun nextEpisodeAlone() {
        val body = ("""{"status":"success","data":{"key":{"tmdb_series_id":95396,"season_number":2,"episode_number":1},""" +
            """"playable_media_id":null,"reason":"first_unwatched"}}""").toByteArray()
        assertEquals(
            NextEpisodeHint(2u.toUShort(), 1u.toUShort(), null, NextEpisodeReason.FIRST_UNWATCHED),
            decodeNextEpisode(95396uL, 200.toUShort(), null, body),
        )
        assertNull(decodeNextEpisode(95396uL, 200.toUShort(), null, """{"status":"success","data":null}""".toByteArray()))
    }
}
