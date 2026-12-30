package com.ferrex.android.core.di

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.clientcore.ClientCoreCorpus
import com.ferrex.android.core.playback.EpisodeMarker
import com.ferrex.android.core.playback.EpisodeSequence
import com.ferrex.android.core.playback.FilmOpening
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmScreen
import kotlinx.coroutines.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class AcknowledgedChannelStreamPreparationTest {
    @Test fun acknowledgedContextUsesItsFileAndPositionWithoutStartResumeRefreshOrLateAuthorityAdmission() = runBlocking {
        MockWebServer().use { server ->
            server.start()
            val current = AtomicBoolean(true); val captures = AtomicInteger()
            val context = ChannelPlaybackContext.Personal(channelBinding(server.url("/ferrex/").toString()), 3, 2, personalTicket())
            val file = "a0000000-0000-0000-0000-000000000001"
            val route = PlaybackRouteContract(file, CH_MEDIA, BrowseMediaType.Episode, 0.0, false,
                MediaRouteArgs(BrowseMediaType.Episode, CH_MEDIA, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString())
            val preparation = AcknowledgedChannelStreamPreparation { captured ->
                assertEquals(context, captured); captures.incrementAndGet()
                ChannelStreamCredentials("captured-authority") { current.get() }
            }
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"access_token":"stream-only","expires_in":3600}}"""))
            val first = preparation.prepare(context, route, null) as ApiResult.Success
            assertEquals(context.ticket.ticket.resume_position_ms, first.data.startPositionMs)
            assertTrue(first.data.streamUrl.contains("/ferrex/api/v1/stream/$file?access_token=stream-only"))
            val firstRequest = server.takeRequest()
            assertEquals("GET", firstRequest.method); assertEquals("/ferrex/api/v1/stream/$file/ticket", firstRequest.path)
            assertEquals("Bearer captured-authority", firstRequest.getHeader("Authorization"))
            val entered = CountDownLatch(1); val release = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse {
                entered.countDown(); check(release.await(5, TimeUnit.SECONDS))
                return MockResponse().setBody("""{"status":"success","data":{"access_token":"obsolete-stream","expires_in":3600}}""")
            } }
            val pending = async { preparation.prepare(context, route, 1234) }
            try {
                assertTrue(withContext(Dispatchers.IO) { entered.await(3, TimeUnit.SECONDS) })
                current.set(false)
            } finally { release.countDown() }
            assertTrue(pending.await() is ApiResult.NetworkError)
            assertEquals(2, server.requestCount); assertEquals(2, captures.get())
            assertEquals("GET", server.takeRequest().method)
            current.set(true)
            server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest) = MockResponse().setResponseCode(401) }
            val refused = preparation.prepare(context, route, 1234)
            assertTrue(refused is ApiResult.HttpError && refused.code == 401)
            assertEquals(3, server.requestCount); assertEquals(3, captures.get())
            assertEquals("GET", server.takeRequest().method)
            assertEquals(CH_OPERATION, context.ticket.ticket.directive_id)
            assertEquals(CH_VIEWING, context.ticket.viewing_binding.viewing_id)
        }
    }

    @Test fun aConnectionThatDiedSinceTheLastFilmDoesNotStopTheNext() = runBlocking {
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest) = MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AT_END)
                    .setBody("""{"status":"success","data":{"access_token":"stream-only","expires_in":3600}}""")
            }
            server.start()
            val context = ChannelPlaybackContext.Personal(channelBinding(server.url("/ferrex/").toString()), 3, 2, personalTicket())
            val file = "a0000000-0000-0000-0000-000000000001"
            val route = PlaybackRouteContract(file, CH_MEDIA, BrowseMediaType.Episode, 0.0, false,
                MediaRouteArgs(BrowseMediaType.Episode, CH_MEDIA, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString())
            val preparation = AcknowledgedChannelStreamPreparation { ChannelStreamCredentials("captured-authority") { true } }
            repeat(3) {
                val prepared = preparation.prepare(context, route, 1234)
                assertTrue("$prepared", prepared is ApiResult.Success)
                delay(50) // Until the end of the connection is here.
            }
        }
    }

    @Test fun aFilmIsAskedForWithTheCapturedAuthorityOnly() = runBlocking {
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest) = MockResponse().setBody(
                    if (request.path!!.endsWith("/ticket")) """{"status":"success","data":{"access_token":"stream-only","expires_in":3600}}"""
                    else ClientCoreCorpus.fixture("playback", "converted").bytes.decodeToString())
            }
            server.start()
            val current = AtomicBoolean(true)
            val context = ChannelPlaybackContext.Personal(channelBinding(server.url("/ferrex/").toString()), 3, 2, personalTicket())
            val file = "a0000000-0000-0000-0000-000000000001"
            val route = PlaybackRouteContract(file, CH_MEDIA, BrowseMediaType.Episode, 0.0, false,
                MediaRouteArgs(BrowseMediaType.Episode, CH_MEDIA, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString())
            val preparation = AcknowledgedChannelStreamPreparation { ChannelStreamCredentials("captured-authority") { current.get() } }
            val film = FilmOpening(FilmPlaybackHandle(file)) { FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }

            val prepared = withContext(film) { preparation.prepare(context, route, 1234) } as ApiResult.Success
            assertNotNull(prepared.data.film?.stream)
            val requests = List(2) { server.takeRequest() }
            assertEquals(setOf("GET /ferrex/api/v1/stream/$file/ticket", "POST /ferrex/api/v1/stream/$file/playback"),
                requests.map { "${it.method} ${it.path}" }.toSet())
            assertTrue(requests.all { it.getHeader("Authorization") == "Bearer captured-authority" })
            film.close()
            assertEquals("DELETE", server.takeRequest(3, TimeUnit.SECONDS)?.method)
            // Nothing leaves once the authority is gone.
            current.set(false)
            film.close()
            assertNull(server.takeRequest(300, TimeUnit.MILLISECONDS))
        }
    }

    private val file = "a0000000-0000-0000-0000-000000000001"
    private fun ordered(type: BrowseMediaType, occurrence: String? = null) = PlaybackRouteContract(file, CH_MEDIA, type, 0.0, false,
        MediaRouteArgs(type, CH_MEDIA, CH_CHANNEL, BrowseSourceSurface.LibraryGrid).toRouteString(), channelOccurrence = occurrence)

    @Test fun anEpisodeOfOnesOwnBringsTheWholeOrderOfItsSeries() = runBlocking {
        MockWebServer().use { server ->
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest) = MockResponse().setBody("""{"status":"success","data":{
                    "access_token":"stream-only","expires_in":3600,"episode_sequence":{"episodes":["b","a","c"],"stop_after":["a"],
                    "dialogue":"ja:en","markers":[{"kind":"ending","start_ms":60000,"end_ms":90000}]}}}""")
            }
            server.start()
            val origin = server.url("/ferrex/").toString()
            val streams = CapturedPlaybackStreamPreparation()
            val credentials = ChannelStreamCredentials("captured-authority") { true }
            suspend fun sequence(route: PlaybackRouteContract, own: Boolean) =
                (streams.prepare(origin, route, 0, credentials, ownOrder = own) as ApiResult.Success).data.episodeSequence

            assertEquals(EpisodeSequence(listOf("b", "a", "c"), listOf("a"), "ja:en", listOf(EpisodeMarker("ending", 60_000, 90_000))),
                sequence(ordered(BrowseMediaType.Episode), own = true))
            // A film has no order. A screen in a channel follows the channel's, and so does whoever joined one.
            assertNull(sequence(ordered(BrowseMediaType.Movie), own = true))
            assertNull(sequence(ordered(BrowseMediaType.Episode, occurrence = CH_VIEWING), own = true))
            assertNull(sequence(ordered(BrowseMediaType.Episode), own = false))
            val context = ChannelPlaybackContext.Personal(channelBinding(origin), 3, 2, personalTicket())
            val channel = AcknowledgedChannelStreamPreparation { credentials }.prepare(context, ordered(BrowseMediaType.Episode), 0)
            assertNull((channel as ApiResult.Success).data.episodeSequence)
        }
    }

    /** The server lists up to 8192 episodes, and can name nearly all of them again as places to stop. */
    @Test fun theLongestSeriesStillPlaysAndAnEndlessAnswerDoesNot() = runBlocking {
        MockWebServer().use { server ->
            server.start()
            val streams = CapturedPlaybackStreamPreparation()
            val credentials = ChannelStreamCredentials("captured-authority") { true }
            val episodes = List(8_192) { "00000000-0000-4000-8000-%012d".format(it) }
            val listed = episodes.joinToString(",") { "\"$it\"" }
            fun answer(more: String = "") = MockResponse().setBody("""{"status":"success","data":{"access_token":"stream-only",
                "expires_in":3600,"episode_sequence":{"episodes":[$listed],"stop_after":[$listed]}$more}}""")
            server.enqueue(answer())
            val prepared = streams.prepare(server.url("/").toString(), ordered(BrowseMediaType.Episode), 0, credentials, ownOrder = true)
            assertEquals(episodes, (prepared as ApiResult.Success).data.episodeSequence?.episodes)
            server.enqueue(answer(""","padding":"${"x".repeat(1 shl 20)}"""))
            val refused = streams.prepare(server.url("/").toString(), ordered(BrowseMediaType.Episode), 0, credentials, ownOrder = true)
            assertTrue("$refused", refused is ApiResult.ParseError)
        }
    }
}
