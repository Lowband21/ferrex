package com.ferrex.android.core.playback

import android.app.Application
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.clientcore.ClientCoreCorpus
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmScreen
import com.ferrex.connectivity.FilmSubtitleChoice
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.util.concurrent.AbstractExecutorService
import java.util.concurrent.TimeUnit

/** The opening of a film as the controller sees it, with the shared rules and a server that answers in place. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class FilmOpeningTest {
    private val requests = mutableListOf<Request>()
    /** In order. The last one stays. */
    private val answers = ArrayDeque<Pair<Int, String>>()
    private var tickets = 0
    private var online = true
    /** Connections open, and then nothing comes. */
    private var silent = false
    /** What the player says. */
    private var place: Long? = null
    private val media = "a0000000-0000-4000-8000-000000000001"

    private fun fixture(name: String) = ClientCoreCorpus.fixture("playback", name).bytes.decodeToString()
    private fun answer(status: Int, body: String) { answers += status to body }
    private fun body(index: Int): JsonObject = Json.parseToJsonElement(
        Buffer().also { requests[index].body!!.writeTo(it) }.readUtf8()).jsonObject

    private val client = OkHttpClient.Builder().dispatcher(okhttp3.Dispatcher(Immediately())).addInterceptor { chain ->
        requests += chain.request()
        val (status, body) = if (answers.size > 1) answers.removeFirst() else answers.first()
        if (status == 0 || !online) throw java.io.IOException("offline")
        Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(status).message("fixture")
            .body(body.toResponseBody()).build()
    }.build()

    private fun film(device: suspend () -> FilmDevice = { FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }) =
        FilmOpening(FilmPlaybackHandle(media), device).also { film ->
            film.calls = { client.newCall(it.toHttp("https://ferrex.example/".toHttpUrl())) }
        }

    private val route = PlaybackRouteContract(media, "logical", BrowseMediaType.Movie, null, true, "media/movie/logical")
    private val addresses = PlaybackStreamUrlFactory(ServerConfig().apply { setUrl("https://ferrex.example") })
    private val transport = object : PlaybackTicketTransport {
        override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
            if (silent) delay(60_000)
            return if (online) ApiResult.Success(PlaybackTicket("ticket-${++tickets}", 60)) else ApiResult.NetworkError("offline")
        }
    }
    private fun TestScope.controller(film: FilmOpening) = PlaybackController(route = route, ticketTransport = transport,
        streamUrlFactory = addresses, progressReporter = null, scope = this, retryPolicy = PlaybackRetryPolicy(maxAutoRetries = 0),
        onSessionInvalidated = { error("No sign-in was refused") }, film = film, position = { place }, clock = { testScheduler.currentTime })

    private val PlaybackController.prepared get() = (state.value as PlaybackPlayerState.Ready).prepared
    private val PlaybackController.failure get() = (state.value as PlaybackPlayerState.Error).failure

    @Test fun theServerSaysHowTheFilmPlaysAndTheTicketStaysWithTheOriginal() = runTest {
        answer(200, fixture("converted"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        assertEquals("https://ferrex.example/api/v1/stream/$media/playback", requests.single().url.toString())
        assertEquals("POST", requests.single().method)
        val prepared = controller.prepared
        assertEquals("https://ferrex.example/api/v1/stream/$media?access_token=ticket-1", prepared.streamUrl)
        assertTrue(prepared.film!!.stream!!.startsWith("?transcode_session="))
        assertEquals(FilmSubtitleChoice.Track(4u), prepared.film!!.drawn)
    }

    @Test fun withoutAnAnswerTheOriginalPlaysAsItAlwaysDid() = runTest {
        for ((status, body) in listOf(0 to "", 404 to "", 500 to "broken")) {
            answers.clear(); answer(status, body)
            val controller = controller(film())
            controller.prepare()
            advanceUntilIdle()
            assertNull("HTTP $status", controller.prepared.film!!.stream)
        }
        val unknown = controller(film { error("Android names no video decoders") })
        unknown.prepare()
        advanceUntilIdle()
        assertNull(unknown.prepared.film!!.stream)
        assertEquals(3, requests.size)
    }

    @Test fun aFilmThatNothingHerePlaysSaysWhyInTheServersWords() = runTest {
        answer(422, """{"status":"error","error":"This device cannot play AC-4 sound"}""")
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        assertEquals("This device cannot play AC-4 sound", controller.failure.message)
        assertEquals(1, requests.size)
    }

    @Test fun aDecoderThatGivesUpLeadsToAnotherFormAtTheSamePlace() = runTest {
        answer(200, fixture("original")); answer(200, fixture("converted"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        assertNull(controller.prepared.film!!.stream)

        controller.onPlayerError(PlaybackFailure(PlaybackFailureKind.VideoDecoder, "The video decoder stopped (HEVC)."), 41_000)
        assertTrue(controller.state.value is PlaybackPlayerState.Loading)
        advanceUntilIdle()
        assertEquals(41_000L, controller.prepared.startPositionMs)
        assertTrue(controller.prepared.film!!.stream != null)
        assertEquals(JsonArray(listOf(JsonObject(mapOf("player" to JsonPrimitive("media3"), "method" to JsonPrimitive("original"),
            "part" to JsonPrimitive("video"))))), body(1)["failed"])
        assertEquals("41.0", body(1).getValue("position").jsonPrimitive.content)
        assertEquals("The stream's own ticket", 2, tickets)
    }

    @Test fun aProblemThatNoOtherFormSolvesReachesTheViewerUnchanged() = runTest {
        answer(200, fixture("original"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        val output = PlaybackFailure(PlaybackFailureKind.Output, "The device could not open the media output. Try playback again.")
        controller.onPlayerError(output, 41_000)
        advanceUntilIdle()
        assertEquals(output, controller.failure)
        assertEquals(1, requests.size)
    }

    @Test fun aFilmWaitsForTheServerAndGoesOnWhereItStopped() = runTest {
        val gone = PlaybackFailure(PlaybackFailureKind.Network, "Network connection failed while streaming.", autoRetryable = true)
        // The app's own direct connection answers in place of a server that is not there.
        for ((form, trouble) in listOf("original" to gone, "converted" to gone, "converted" to gone.copy(httpStatusCode = 502))) {
            answers.clear(); answer(200, fixture(form))
            val controller = controller(film())
            controller.prepare()
            advanceUntilIdle()
            val stream = controller.prepared.film!!.stream

            online = false
            controller.onPlayerError(trouble, 41_000)
            advanceTimeBy(20_000)
            assertTrue((controller.state.value as PlaybackPlayerState.Loading).reconnecting)
            online = true
            advanceUntilIdle()
            assertEquals(41_000L, controller.prepared.startPositionMs)
            assertEquals(stream, controller.prepared.film!!.stream)
            assertNull("Nothing is wrong with how it played", body(requests.size - 1)["failed"])
        }
    }

    @Test fun aServerThatStaysAwayIsNotAskedForEver() = runTest {
        answer(200, fixture("converted"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        online = false
        val gone = PlaybackFailure(PlaybackFailureKind.Network, "Network connection failed while streaming.")
        controller.onPlayerError(gone, 41_000)
        advanceTimeBy(45_000)
        assertTrue(controller.state.value is PlaybackPlayerState.Loading)
        advanceTimeBy(15_000)
        assertEquals(gone.message, controller.failure.message)

        online = true
        controller.retry()
        advanceUntilIdle()
        assertEquals(41_000L, controller.prepared.startPositionMs)
    }

    @Test fun aServerThatNeverSaysAnythingIsGivenUpAfterThreeMinutes() = runTest {
        answer(200, fixture("converted"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        online = false
        silent = true
        controller.onPlayerError(PlaybackFailureMapper.network(), 41_000)
        advanceTimeBy(175_000)
        assertTrue(controller.state.value is PlaybackPlayerState.Loading)
        advanceTimeBy(15_000)
        assertEquals(PlaybackFailureKind.Network, controller.failure.kind)
    }

    @Test fun aFilmThatIsMovedWhileItWaitsForTheServerGoesOnThere() = runTest {
        answer(200, fixture("original"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        online = false
        place = 41_000
        controller.onPlayerError(PlaybackFailureMapper.network(), 41_000)
        advanceTimeBy(3_000)
        place = 90_000 // By another screen that controls this one.
        online = true
        advanceUntilIdle()
        assertEquals(90_000L, controller.prepared.startPositionMs)
        assertEquals("90.0", body(requests.size - 1).getValue("position").jsonPrimitive.content)
    }

    @Test fun whoeverTriesAgainByHandGivesEveryPlayerAnotherChance() = runTest {
        answer(200, fixture("original")); answer(422, """{"status":"error","error":"Nothing here plays this video"}""")
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        controller.onPlayerError(PlaybackFailure(PlaybackFailureKind.VideoDecoder, "The video decoder stopped (HEVC). Try playback again."), 41_000)
        advanceUntilIdle()
        assertEquals("Nothing here plays this video", controller.failure.message)
        assertTrue("The decoder may only have been taken away", controller.failure.userRetryable)

        answers.clear(); answer(200, fixture("original"))
        controller.retry()
        advanceUntilIdle()
        assertNull(body(requests.size - 1)["failed"])
        assertEquals(41_000L, controller.prepared.startPositionMs)
    }

    @Test fun whenNothingElseComesBackTheViewerReadsWhatWentWrongFirst() = runTest {
        answer(200, fixture("original")); answer(0, "")
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        controller.onPlayerError(PlaybackFailure(PlaybackFailureKind.UnsupportedVideo, "No picture: this device can’t play this video (VC-1).",
            userRetryable = false), 0)
        advanceUntilIdle()
        assertEquals("No picture: this device can’t play this video (VC-1).", controller.failure.message)
    }

    @Test fun otherSubtitlesReplaceTheStreamOnlyOnceTheServerHasThem() = runTest {
        answer(200, fixture("converted"))
        val film = film()
        val controller = controller(film)
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        assertEquals("Drawn already", false, film.choose(FilmSubtitleChoice.Track(4u)))

        val refusals = mutableListOf<PlaybackFailure>()
        assertEquals(true, film.choose(FilmSubtitleChoice.Track(3u)))
        answers.clear(); answer(503, """{"status":"error","error":"busy"}""")
        place = 90_000
        controller.change(refusals::add)
        advanceUntilIdle()
        assertEquals("What plays goes on", before, controller.state.value)
        assertEquals(1, refusals.size)
        assertNull("The refused choice is forgotten", film.choose(FilmSubtitleChoice.Track(4u)))

        assertEquals(true, film.choose(FilmSubtitleChoice.Track(3u)))
        answers.clear(); answer(200, fixture("converted"))
        place = 95_000
        controller.change(refusals::add)
        advanceUntilIdle()
        assertEquals(95_000L, controller.prepared.startPositionMs)
        assertEquals(3, body(requests.size - 1).getValue("subtitle").jsonObject.getValue("track").jsonPrimitive.content.toInt())
        assertEquals(1, refusals.size)
    }

    @Test fun leavingEndsTheServersWork() = runTest {
        answer(200, fixture("converted"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        controller.close()
        assertEquals("DELETE", requests.last().method)
        assertEquals("/api/v1/stream/$media/playback/00000000-0000-4000-8000-000000000512", requests.last().url.encodedPath)
    }

    @Test fun preparationSourcesFindTheFilmWithoutKnowingOfIt() = runTest {
        answer(200, fixture("converted"))
        val film = film()
        val asked = CompletableDeferred<Long?>()
        val controller = PlaybackController(route = route, ticketTransport = null, streamUrlFactory = null, progressReporter = null,
            scope = this, onSessionInvalidated = {}, film = film, preparationSource = { position ->
                asked.complete(position)
                kotlinx.coroutines.currentCoroutineContext()[FilmOpening]!!.open(position ?: 7_000) {
                    ApiResult.Success(PreparedPlayback(route, "https://ferrex.example/api/v1/stream/$media?access_token=t", 7_000, 60))
                }
            })
        controller.prepare()
        advanceUntilIdle()
        assertNull(asked.await())
        assertTrue(controller.prepared.film!!.stream != null)
        assertEquals("7.0", body(0).getValue("position").jsonPrimitive.content)
    }

    private class Player : SessionPlayer {
        lateinit var events: SessionPlayer.Events
        var preparations = 0
        var restored = 0
        var playWhenReady = false
        override val media3 = java.lang.reflect.Proxy.newProxyInstance(Player::class.java.classLoader,
            arrayOf(androidx.media3.common.Player::class.java)) { _, method, arguments ->
            when (method.name) {
                "getPlayWhenReady" -> playWhenReady
                "setPlayWhenReady" -> { playWhenReady = arguments[0] as Boolean; null }
                "isCommandAvailable" -> true
                "getAvailableCommands" -> androidx.media3.common.Player.Commands.EMPTY
                "getPlaybackState" -> androidx.media3.common.Player.STATE_READY
                "getVolume" -> 1f
                "seekTo" -> error("There is nothing to seek in")
                else -> null
            }
        } as androidx.media3.common.Player
        override val positionMs = 42_000L
        override val durationMs = 100_000L
        override val playing = true
        override fun prepare(playback: PreparedPlayback) { preparations++; playWhenReady = playback.playWhenReady }
        override fun restoreSubtitles() { restored++ }
        override fun listen(events: SessionPlayer.Events) { this.events = events }
        override fun release() = Unit
    }

    private fun TestScope.host(player: Player, film: FilmOpening) = PlaybackSessionHost(
        { BoundPlaybackSession(transport, addresses, null, null, { true }, {}, {}, { _, _ -> }, filmCalls = film.calls) },
        MutableStateFlow(0), { player }, ownerScope = backgroundScope, openFilm = { film })

    @Test fun subtitlesChosenWhileOthersAreOnTheirWayAreTheOnesShown() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, fixture("converted"))
        val gate = MutableStateFlow(true)
        val player = Player()
        val host = host(player, film { gate.first { it }; FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) })
        try {
            assertTrue(host.launch(route)); runCurrent()
            assertTrue(player.events.subtitlesShown(FilmSubtitleChoice.Track(4u)))

            gate.value = false
            assertFalse(player.events.subtitlesShown(FilmSubtitleChoice.Track(3u))); runCurrent()
            assertFalse("Still on their way", player.events.subtitlesShown(FilmSubtitleChoice.Track(3u)))
            assertTrue("In the picture already", player.events.subtitlesShown(FilmSubtitleChoice.Track(4u)))
            gate.value = true; runCurrent()
            assertEquals(1 to 0, player.preparations to player.restored)

            // What is on its way when the film ends would only start it again.
            gate.value = false
            assertFalse(player.events.subtitlesShown(FilmSubtitleChoice.Track(3u))); runCurrent()
            player.events.ended()
            gate.value = true; runCurrent()
            assertEquals(1 to 1, player.preparations to player.restored)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    @Test fun aPauseHoldsUntilTheFilmIsBack() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, fixture("original"))
        val player = Player()
        val host = host(player, film())
        try {
            assertTrue(host.launch(route)); runCurrent()
            assertTrue(player.playWhenReady)
            online = false
            player.events.error(PlaybackFailureMapper.network()); runCurrent()
            assertTrue((host.state.value as PlaybackPlayerState.Loading).reconnecting)
            assertFalse(host.notificationControlsCurrent)
            assertTrue(host.notificationPauseCurrent)
            host.screenPlayer!!.pause()
            host.screenPlayer!!.seekTo(90_000)
            assertFalse(player.playWhenReady)

            online = true
            advanceTimeBy(60_000)
            assertEquals(2, player.preparations)
            assertFalse(player.playWhenReady)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    @Test fun aRefusedSubtitlePutsTheOldOnesBackAndTellsTheViewer() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, fixture("converted"))
        val player = Player()
        val host = host(player, film())
        try {
            assertTrue(host.launch(route)); runCurrent()
            assertEquals(1, player.preparations)
            assertTrue("Drawn already", player.events.subtitlesShown(FilmSubtitleChoice.Track(4u)))

            answers.clear(); answer(503, """{"status":"error","error":"busy"}""")
            assertFalse(player.events.subtitlesShown(FilmSubtitleChoice.Track(3u))); runCurrent()
            assertEquals(1 to 1, player.preparations to player.restored)
            assertEquals("These subtitles are not available right now.", host.controlProblem.value)
            advanceTimeBy(6_001)
            assertNull(host.controlProblem.value)

            answers.clear(); answer(200, fixture("converted"))
            assertFalse(player.events.subtitlesShown(FilmSubtitleChoice.Track(3u))); runCurrent()
            assertEquals(2 to 1, player.preparations to player.restored)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    /** OkHttp's callbacks then run before a call returns, in the test's own order. */
    private class Immediately : AbstractExecutorService() {
        override fun execute(command: Runnable) = command.run()
        override fun shutdown() = Unit
        override fun shutdownNow() = emptyList<Runnable>()
        override fun isShutdown() = false
        override fun isTerminated() = false
        override fun awaitTermination(timeout: Long, unit: TimeUnit) = true
    }
}
