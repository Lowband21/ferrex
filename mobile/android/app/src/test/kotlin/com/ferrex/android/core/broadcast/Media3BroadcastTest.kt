package com.ferrex.android.core.broadcast

import android.app.Application
import android.net.Uri
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.hls.playlist.HlsMediaPlaylist
import androidx.media3.exoplayer.hls.playlist.HlsMultivariantPlaylist
import androidx.media3.exoplayer.hls.playlist.HlsPlaylistParser
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** These are exact outputs of the server's Timeline, checked in its Rust suite. */
@androidx.annotation.OptIn(UnstableApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class Media3BroadcastTest {
    private val folder =
        "https://ferrex.invalid/api/v1/live/screens/11111111-1111-4111-8111-111111111111/"

    private fun parse(name: String) =
        requireNotNull(javaClass.getResourceAsStream("/broadcast/$name.m3u8")).use {
            HlsPlaylistParser().parse(Uri.parse(folder + name + ".m3u8"), it)
        }

    @Test
    fun eventCanStartAtZeroAndSeekUpToTheLastClosedSegment() {
        val event = parse("growing") as HlsMediaPlaylist
        assertEquals(HlsMediaPlaylist.PLAYLIST_TYPE_EVENT, event.playlistType)
        assertTrue(event.preciseStart)
        assertEquals(0L, event.startOffsetUs)
        assertEquals(28_600_000L, event.durationUs)
        assertFalse(event.hasEndTag)
        assertTrue(event.hasProgramDateTime)
        assertEquals(1_771_099_200_000_000L, event.startTimeUs)
    }

    @Test
    fun expiredSegmentsAndSignalResetsKeepSubtitlesOnTheSameClock() {
        val master = parse("index") as HlsMultivariantPlaylist
        val text = master.subtitles.single()
        assertEquals("en", text.format.language)
        val video = master.variants.single().url
        assertEquals("stream.m3u8", video.lastPathSegment)
        assertEquals("text0.m3u8", text.url?.lastPathSegment)
        assertEquals("00000000-0000-0000-0000-000000000000", video.getQueryParameter("key"))
        assertEquals(video.getQueryParameter("key"), text.url?.getQueryParameter("key"))

        val live = parse("live") as HlsMediaPlaylist
        val captions = parse("text0") as HlsMediaPlaylist
        for (list in listOf(live, captions)) {
            assertFalse(list.hasEndTag)
            assertEquals(2L, list.mediaSequence)
            assertEquals(10_000_000L, list.targetDurationUs)
            assertEquals(1_771_099_212_700_000L, list.startTimeUs)
            assertEquals(15_900_000L, list.durationUs)
            assertEquals(
                listOf(0, 1, 1, 1, 1),
                list.segments.map { it.relativeDiscontinuitySequence },
            )
        }
        live.segments.zip(captions.segments).forEach { (part, sub) ->
            assertEquals(part.relativeStartTimeUs, sub.relativeStartTimeUs)
            assertEquals(part.durationUs, sub.durationUs)
            assertEquals(part.url.replace(".ts?", ".0.vtt?"), sub.url)
        }
    }
}
