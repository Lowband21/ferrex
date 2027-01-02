package com.ferrex.android.core.playback

import android.app.Application
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.ChannelPlaybackContext
import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.core.channels.personalTicket
import com.ferrex.android.core.clientcore.ClientCoreCorpus
import com.ferrex.android.core.playback.cut.ExcerptSource
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmLoading
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmQuality
import com.ferrex.connectivity.FilmScreen
import com.ferrex.connectivity.FilmSubtitleChoice
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.emptyFlow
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
    /** The server gives tickets, though it may take a while to refuse one. */
    private var admitted = true
    /** Connections open, and then nothing comes. */
    private var silent = false
    /** What the player says. */
    private var place: Long? = null
    /** What the ticket says about the series of the file that was asked for. */
    private var series: EpisodeSequence? = null
    private var nowMs = 0L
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

    private fun film(device: suspend (Map<String, Double>) -> FilmDevice = { FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }) =
        FilmOpening(FilmPlaybackHandle(media), { nowMs }, device = device).also { film ->
            film.calls = { client.newCall(it.toHttp("https://ferrex.example/".toHttpUrl())) }
        }

    private val route = PlaybackRouteContract(media, "logical", BrowseMediaType.Movie, null, true, "media/movie/logical")
    private val addresses = PlaybackStreamUrlFactory(ServerConfig().apply { setUrl("https://ferrex.example") })
    private val transport = object : PlaybackTicketTransport {
        override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
            if (silent) delay(60_000)
            if (!admitted) { delay(100); return ApiResult.HttpError(503, "busy") }
            return if (online) ApiResult.Success(PlaybackTicket("ticket-${++tickets}", 60, episodeSequence = series)) else ApiResult.NetworkError("offline")
        }
    }
    private fun TestScope.controller(film: FilmOpening, patient: Boolean = false, halt: () -> Unit = { error("What plays is all right") }) = PlaybackController(
        route = route, ticketTransport = transport, streamUrlFactory = addresses, progressReporter = null, scope = this,
        retryPolicy = PlaybackRetryPolicy(maxAutoRetries = 0), onSessionInvalidated = { error("No sign-in was refused") }, film = film,
        position = { place }, halt = halt, clock = { testScheduler.currentTime }, patient = patient)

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
        answer(422, """{"status":"error","data":{"reasons":[{"kind":"server_busy"}]},"error":"The server is busy"}""")
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        assertEquals("This device cannot play AC-4 sound", controller.failure.message)
        assertFalse(controller.failure.userRetryable)
        assertEquals(1, requests.size)

        // It may have time for the film later.
        controller.prepare()
        advanceUntilIdle()
        assertEquals("The server is busy", controller.failure.message)
        assertTrue(controller.failure.userRetryable)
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
        advanceTimeBy(110_000)
        assertTrue(controller.state.value is PlaybackPlayerState.Loading)
        advanceTimeBy(15_000)
        assertEquals(gone.message, controller.failure.message)

        online = true
        controller.retry()
        advanceUntilIdle()
        assertEquals(41_000L, controller.prepared.startPositionMs)
    }

    @Test fun aFilmThatHasNotBegunWaitsForTheServerToo() = runTest {
        answer(200, fixture("converted"))
        val controller = controller(film(), patient = true)
        online = false
        controller.prepare()
        advanceTimeBy(70_000)
        assertTrue((controller.state.value as PlaybackPlayerState.Loading).reconnecting)
        online = true
        advanceTimeBy(6_000)
        assertEquals(0L, controller.prepared.startPositionMs)
        assertTrue(controller.prepared.film!!.stream != null)
        assertNull("Nothing is wrong with how it plays", body(requests.size - 1)["failed"])
    }

    @Test fun aFilmThatDoesNotBeginAsksTheViewerAfterThreeMinutes() = runTest {
        answer(200, fixture("converted"))
        val controller = controller(film(), patient = true)
        online = false
        controller.prepare()
        advanceTimeBy(175_000)
        assertTrue(controller.state.value is PlaybackPlayerState.Loading)
        advanceTimeBy(10_000)
        assertEquals(PlaybackFailureKind.Network, controller.failure.kind)
        assertTrue(controller.failure.userRetryable)
        // They try again, and have as long as before.
        controller.retry()
        advanceTimeBy(100_000)
        assertTrue(controller.state.value is PlaybackPlayerState.Loading)
        online = true
        advanceUntilIdle()
        assertTrue(controller.state.value is PlaybackPlayerState.Ready)
    }

    @Test fun aServerThatRefusesAFilmIsNotAskedAgain() = runTest {
        answer(422, """{"status":"error","error":"This device cannot play AC-4 sound"}""")
        val controller = controller(film(), patient = true)
        controller.prepare()
        advanceUntilIdle()
        assertEquals("This device cannot play AC-4 sound", controller.failure.message)
        assertEquals(1, requests.size)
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

        val refusals = mutableListOf<String?>()
        assertEquals(true, film.choose(FilmSubtitleChoice.Track(3u)))
        answers.clear(); answer(503, """{"status":"error","error":"busy"}""")
        place = 90_000
        controller.changeSubtitles(refusals::add)
        advanceUntilIdle()
        assertEquals("What plays goes on", before, controller.state.value)
        assertEquals("Told that they do not come", listOf(null), refusals)
        assertNull("The refused choice is forgotten", film.choose(FilmSubtitleChoice.Track(4u)))

        assertEquals(true, film.choose(FilmSubtitleChoice.Track(3u)))
        answers.clear(); answer(200, fixture("converted").replace("00000512", "00000513"))
        place = 95_000
        controller.changeSubtitles(refusals::add)
        advanceUntilIdle()
        assertEquals(95_000L, controller.prepared.startPositionMs)
        assertEquals(3, body(requests.size - 1).getValue("subtitle").jsonObject.getValue("track").jsonPrimitive.content.toInt())
        assertEquals(1, refusals.size)

        // Another request takes the place of theirs, and nothing comes of it either.
        answers.clear(); answer(503, """{"status":"error","error":"busy"}""")
        assertEquals(true, film.choose(FilmSubtitleChoice.Off))
        controller.changeSubtitles(refusals::add)
        controller.choose(FilmQuality.P720) { error("One sentence is enough") }
        advanceUntilIdle()
        assertEquals(listOf(null, null), refusals)
    }

    @Test fun anotherQualityReplacesTheStreamOrTheViewerHearsThatItDoesNotCome() = runTest {
        answer(200, fixture("original"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        val refusals = mutableListOf<String?>()
        controller.choose(FilmQuality.AUTO, refusals::add)
        advanceUntilIdle()
        assertEquals("Chosen already", 1, requests.size)

        controller.choose(FilmQuality.ORIGINAL, refusals::add)
        advanceUntilIdle()
        assertEquals("original", body(1).getValue("quality").jsonPrimitive.content)
        assertEquals("It plays already", emptyList<String?>(), refusals)

        for ((status, said) in listOf(503 to null, 422 to "This server does not convert videos")) {
            answers.clear(); answer(status, """{"status":"error","error":"${said ?: "busy"}"}""")
            controller.choose(FilmQuality.P720, refusals::add)
            advanceUntilIdle()
            assertEquals("What plays goes on", before, controller.state.value)
            assertEquals("Told that it does not come", said, refusals.removeAt(0))
        }

        online = false
        val asked = requests.size
        controller.choose(FilmQuality.P480, refusals::add)
        advanceUntilIdle()
        assertEquals("No ticket, and so no question", asked to null, requests.size to refusals.removeAt(0))
        online = true

        answers.clear(); answer(200, fixture("converted"))
        place = 95_000
        controller.choose(FilmQuality.P480, refusals::add)
        // These are in the original as well.
        controller.keepSubtitles()
        advanceUntilIdle()
        assertEquals("480p", body(requests.size - 1).getValue("quality").jsonPrimitive.content)
        assertEquals(95_000L, controller.prepared.startPositionMs)
        assertTrue(controller.prepared.film!!.stream != null)
        assertEquals(emptyList<String?>(), refusals)
    }

    @Test fun anAnswerThatThePlayerNeverGetsChangesNothing() = runTest {
        answer(200, fixture("original")); answer(200, fixture("converted"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        val refusals = mutableListOf<String?>()
        admitted = false
        controller.choose(FilmQuality.P720, refusals::add)
        advanceUntilIdle()
        assertEquals("The server has answered, but gave no ticket for it", 2, requests.size)
        assertEquals(before to listOf<String?>(null), controller.state.value to refusals)

        admitted = true
        controller.choose(FilmQuality.P720, refusals::add)
        advanceUntilIdle()
        assertEquals("What plays is still the original", "00000000-0000-4000-8000-000000000511", body(2).getValue("replaces").jsonPrimitive.content)
        assertTrue(controller.prepared.film!!.stream != null)
    }

    @Test fun aDecoderThatIsTooSlowGetsASmallerPictureWhileTheFilmPlaysOn() = runTest {
        answer(200, fixture("original"))
        val described = mutableListOf<Set<String>>()
        val film = film { limits -> described += limits.keys; FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }
        val controller = controller(film)
        val picture = DecodedPicture("hevc", 3840, 2160, 24.0)
        controller.prepare()
        assertFalse("Nothing plays yet", controller.onStruggle(picture))
        advanceUntilIdle()
        val before = controller.state.value

        // This server makes no smaller one. Slow is better than not at all.
        answers.clear(); answer(422, """{"status":"error","error":"This device cannot play 3840x2160"}"""); answer(200, fixture("original"))
        assertTrue(controller.onStruggle(picture))
        advanceUntilIdle()
        assertEquals(before, controller.state.value)
        assertEquals(listOf(emptySet<String>(), setOf("hevc", "h264"), emptySet()), described)
        assertTrue(controller.onStruggle(picture))
        advanceUntilIdle()
        assertEquals("It was asked for that", 3, requests.size)

        answers.clear(); answer(200, fixture("converted"))
        place = 60_000
        assertTrue(controller.onStruggle(picture.copy(codec = "av1")))
        assertEquals("What plays goes on", before, controller.state.value)
        advanceUntilIdle()
        assertEquals("true", body(3).getValue("still_playing").jsonPrimitive.content)
        assertEquals(60_000L, controller.prepared.startPositionMs)
        assertTrue(controller.prepared.film!!.stream != null)

        val next = film.next(media).also { it.calls = film.calls }
        controller(next).prepare()
        advanceUntilIdle()
        assertEquals("The next film knows", setOf("hevc", "h264", "av1"), described.last())
    }

    @Test fun whoChoosesTheOriginalByHandGetsItFromASlowDecoderToo() = runTest {
        answer(200, fixture("converted"))
        val described = mutableListOf<Set<String>>()
        val film = film { limits -> described += limits.keys; FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }
        val controller = controller(film)
        controller.prepare()
        advanceUntilIdle()
        val picture = DecodedPicture("h264", 1920, 1080, 60.0)
        controller.onStruggle(picture)
        advanceUntilIdle()
        assertEquals(setOf("h264"), described.last())

        answers.clear(); answer(200, fixture("original"))
        controller.choose(FilmQuality.ORIGINAL) { error("It comes") }
        advanceUntilIdle()
        assertNull(controller.prepared.film!!.stream)
        assertEquals(emptySet<String>(), described.last())
        controller.onStruggle(picture)
        advanceUntilIdle()
        assertEquals(3, requests.size)

        // It does not play after all, and what comes instead is also too much for the decoder.
        answers.clear(); answer(200, fixture("converted"))
        controller.onPlayerError(PlaybackFailure(PlaybackFailureKind.VideoDecoder, "The video decoder stopped (H.264)."), 0)
        advanceUntilIdle()
        assertTrue(controller.prepared.film!!.stream != null)
        controller.onStruggle(picture)
        advanceUntilIdle()
        assertEquals(setOf("h264"), described.last())

        // Asked for once more, it gets another try.
        answers.clear(); answer(200, fixture("original"))
        controller.choose(FilmQuality.ORIGINAL) { error("It comes") }
        advanceUntilIdle()
        assertNull(controller.prepared.film!!.stream)
        assertEquals(emptySet<String>(), described.last())
        assertNull(body(5)["failed"])
    }

    /** Says for [seconds] that the film does not come fast enough, or that it plays. */
    private fun TestScope.load(seconds: Int, waiting: Boolean, bytesASecond: Long = 1_000_000, say: (FilmLoading) -> Unit) = repeat(seconds) {
        nowMs += 1_000
        val received = (nowMs / 1_000 * bytesASecond).toULong()
        say(FilmLoading(waiting, if (waiting) 60_000u else nowMs.toULong(), (nowMs + 60_000).toULong(), received))
        runCurrent()
    }

    private fun TestScope.load(controller: PlaybackController, seconds: Int, waiting: Boolean, measured: Pair<Long, Long> = 0L to 0L) =
        load(seconds, waiting) { loading ->
            place = 60_000
            controller.onLoading(loading) { _, done -> done(measured.first, measured.second) }
        }

    @Test fun aConnectionThatIsTooSlowGetsLessAndTheOriginalComesBack() = runTest {
        answer(200, fixture("original"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        load(controller, 60, waiting = false)
        assertEquals("Nothing is wrong", 1, requests.size)

        answers.clear(); answer(200, fixture("converted"))
        load(controller, 5, waiting = true)
        assertEquals("8000000", body(1).getValue("connection").jsonPrimitive.content)
        assertEquals("true", body(1).getValue("still_playing").jsonPrimitive.content)
        assertEquals(60_000L, controller.prepared.startPositionMs)
        assertTrue(controller.prepared.film!!.stream != null)
        assertEquals(8_000_000uL, controller.prepared.film!!.connection)

        answers.clear(); answer(200, fixture("original"))
        load(controller, 60, waiting = false, measured = 8_000_000L to 500L)
        assertEquals("Measured, and asked for more", 3, requests.size)
        assertNull(body(2)["connection"])
        assertNull(controller.prepared.film!!.stream)
    }

    @Test fun whenTheServerHasNothingBetterTheFilmPlaysOnUndisturbed() = runTest {
        answer(200, fixture("original"))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        load(controller, 30, waiting = true)
        assertEquals(2, requests.size)
        assertEquals(before, controller.state.value)
        // A viewer who asks for another try gets one.
        controller.retry()
        advanceUntilIdle()
        assertTrue(before != controller.state.value)
    }

    @Test fun aLimitForMobileDataAppliesAtOnceAndToTheNextFilm() = runTest {
        answer(200, fixture("original"))
        val film = film()
        val controller = controller(film)
        film.allow(4_000_000)
        controller.prepare()
        advanceUntilIdle()
        assertEquals("4000000", body(0).getValue("limit").jsonPrimitive.content)
        film.allow(4_000_000)
        load(controller, 5, waiting = false)
        assertEquals(1, requests.size)
        film.allow(null)
        load(controller, 1, waiting = false)
        assertEquals(2, requests.size)
        assertNull(body(1)["limit"])

        // As the phone leaves its Wi-Fi, the first request can get lost.
        answers.clear(); answer(0, ""); answer(200, fixture("original"))
        film.allow(1_500_000)
        load(controller, 10, waiting = false)
        assertEquals(4, requests.size)
        assertEquals("1500000", body(3).getValue("limit").jsonPrimitive.content)

        val next = film.next(media).apply { calls = film.calls }
        controller(next).prepare()
        advanceUntilIdle()
        assertEquals("1500000", body(4).getValue("limit").jsonPrimitive.content)
    }

    @Test fun aFilmThatCannotKeepToTheLimitStops() = runTest {
        answer(200, fixture("original"))
        val film = film()
        var halted = 0
        val controller = controller(film, halt = { halted++ })
        controller.prepare()
        advanceUntilIdle()
        answers.clear(); answer(422, """{"status":"error","error":"This video takes more than your data limit"}""")
        film.allow(1_500_000)
        load(controller, 1, waiting = false)
        assertEquals("This video takes more than your data limit" to 1, controller.failure.message to halted)
        assertTrue("There may be Wi-Fi by then", controller.failure.userRetryable)

        answers.clear(); answer(200, fixture("original"))
        film.allow(null)
        controller.retry()
        advanceUntilIdle()
        assertEquals(60_000L, controller.prepared.startPositionMs)
    }

    private fun JsonObject.said(name: String) = get(name)?.jsonPrimitive?.content

    @Test fun anotherFileOfTheTitleTakesOverWhereTheViewerIs() = runTest {
        answer(200, played("original", TitleFile.Here))
        val gate = MutableStateFlow(true)
        val film = film { gate.first { it }; FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }
        val controller = controller(film)
        controller.prepare()
        advanceUntilIdle()
        val shown = film.view(null, null, null)
        assertEquals(listOf("This server" to true, "Aunt Olive" to false, "Uncle Bob" to false), shown.sources.map { it.name to it.plays })
        controller.pick(TitleFile.Here.id) { error("It plays") }
        advanceUntilIdle()
        assertEquals("It plays already", 1, requests.size)

        // Both are originals. The player finds the other one under the same address.
        answers.clear(); answer(200, played("original", TitleFile.Olive))
        val before = controller.state.value
        gate.value = false
        controller.pick(TitleFile.Olive.id) { error("It comes") }
        runCurrent()
        assertEquals("What plays goes on", before, controller.state.value)
        place = 95_000
        gate.value = true
        advanceUntilIdle()
        assertEquals(listOf(TitleFile.Olive.id, "0.0", "true"), listOf("pick", "position", "still_playing").map { body(1).said(it) })
        assertTrue(before != controller.state.value)
        assertEquals("It has played on meanwhile", 95_000L, controller.prepared.startPositionMs)
        assertTrue(film.plays(TitleFile.Olive.id))

        controller.choose(FilmQuality.P480) { }
        advanceUntilIdle()
        assertNull("The server knows by now", body(2)["pick"])
    }

    @Test fun anotherCutStartsWhereTheServerSays() = runTest {
        answer(200, played("original", TitleFile.Olive, startsAt = 1_800.5))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        assertEquals("The launch had 0 in mind", "0.0" to 1_800_500L, body(0).said("position") to controller.prepared.startPositionMs)

        answers.clear(); answer(200, played("original", TitleFile.Here, startsAt = 0.0))
        place = 2_000_000
        controller.pick(TitleFile.Here.id) { error("It comes") }
        advanceUntilIdle()
        assertEquals("The player was at 2000", "2000.0" to 0L, body(1).said("position") to controller.prepared.startPositionMs)

        // Within one file the player knows best.
        answers.clear(); answer(200, played("converted", TitleFile.Here, startsAt = 0.0))
        place = 60_000
        controller.choose(FilmQuality.P720) { error("It comes") }
        advanceUntilIdle()
        assertEquals(60_000L, controller.prepared.startPositionMs)
    }

    private val sentence = "Nothing comes from Aunt Olive right now. Uncle Bob has it in 720p."

    @Test fun aSourceThatDoesNotComeLeavesWhatPlaysAndTheViewerHearsOfIt() = runTest {
        answer(200, played("original", TitleFile.Here))
        val film = film()
        val controller = controller(film)
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        val refusals = mutableListOf<String?>()
        for ((answer, said) in listOf((503 to """{"status":"error","error":"busy"}""") to null, (0 to "") to null,
            (422 to refused(sentence, TitleFile.Bob)) to sentence,
            // What plays is as good as the one that does not come.
            (200 to played("original", TitleFile.Here, fails = TitleFile.Olive)) to null)) {
            answers.clear(); answers += answer
            controller.pick(TitleFile.Olive.id, refusals::add)
            advanceUntilIdle()
            assertEquals("What plays goes on", before, controller.state.value)
            assertEquals("Told once after $answer", listOf(said), refusals)
            assertTrue("It keeps its mark", film.plays(TitleFile.Here.id))
            refusals.clear()
        }
        assertEquals(listOf(null, "Does not answer", null), film.view(null, null, null).sources.map { it.trouble })

        // Another one can take the place of the one they picked.
        answers.clear(); answer(200, played("original", TitleFile.Bob, fails = TitleFile.Olive))
        controller.pick(TitleFile.Olive.id, refusals::add)
        advanceUntilIdle()
        assertTrue(before != controller.state.value && film.plays(TitleFile.Bob.id))
        assertEquals(listOf<String?>(null), refusals)
    }

    @Test fun whoGoesBackToWhatPlaysStaysWithIt() = runTest {
        answer(200, played("original", TitleFile.Here))
        val gate = MutableStateFlow(true)
        val controller = controller(film { gate.first { it }; FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) })
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        gate.value = false
        controller.pick(TitleFile.Olive.id) { error("Nobody waits for it any more") }
        runCurrent()
        controller.pick(TitleFile.Here.id) { error("It plays") }
        gate.value = true
        advanceUntilIdle()
        assertEquals(before to TitleFile.Here.id, controller.state.value to body(requests.lastIndex).said("pick"))
    }

    @Test fun whatTheServerOffersPlaysOnceTheViewerAgrees() = runTest {
        answer(422, refused(sentence, offer = null))
        val controller = controller(film())
        controller.prepare()
        advanceUntilIdle()
        assertNull("There are others, but none is offered", (controller.state.value as PlaybackPlayerState.Error).offer)
        assertEquals(PlaybackFailureKind.UnsupportedFormat, controller.failure.kind)

        answers.clear(); answer(200, played("original", TitleFile.Olive))
        controller.retry()
        advanceUntilIdle()
        answers.clear(); answer(422, refused(sentence, TitleFile.Bob))
        controller.onPlayerError(PlaybackFailureMapper.fromHttpStatus(503, mediaError = "internal"), 41_000)
        advanceUntilIdle()
        assertEquals(sentence to PlaybackFailureKind.Unavailable, controller.failure.message to controller.failure.kind)
        val offer = (controller.state.value as PlaybackPlayerState.Error).offer!!
        assertEquals("Uncle Bob", offer.name)

        answers.clear(); answer(200, played("original", TitleFile.Bob))
        controller.pick(offer.file) { error("It comes") }
        advanceUntilIdle()
        assertEquals(listOf(TitleFile.Bob.id, "41.0"), listOf("pick", "position").map { body(requests.lastIndex).said(it) })
        assertEquals(41_000L, controller.prepared.startPositionMs)
    }

    /** The ticket is asked for at the same time, and knows only the file that it is for. */
    @Test fun theOpeningOfOneFileIsNotWhereItIsInAnother() = runTest {
        val opening = EpisodeMarker("opening", 2_000, 92_000)
        series = EpisodeSequence(listOf("b", "a"), markers = listOf(opening))
        answer(200, played("original", TitleFile.Olive))
        val controller = controller(film())
        fun known() = controller.prepared.episodeSequence!!.let { it.episodes to it.markers }
        controller.prepare()
        advanceUntilIdle()
        assertEquals("The order is that of the series", listOf("b", "a") to emptyList<EpisodeMarker>(), known())

        for ((file, markers) in listOf(TitleFile.Here to listOf(opening), TitleFile.Bob to emptyList<EpisodeMarker>(), TitleFile.Here to listOf(opening))) {
            answers.clear(); answer(200, played("original", file))
            controller.pick(file.id) { error("It comes") }
            advanceUntilIdle()
            assertEquals("$file", listOf("b", "a") to markers, known())
        }
        answers.clear(); answer(422, refused(sentence, TitleFile.Bob))
        controller.pick(TitleFile.Olive.id) { }
        advanceUntilIdle()
        assertEquals("Its own file goes on", listOf(opening), known().second)
    }

    @Test fun aSubtitleOfOneFileIsNotTheOneWithItsNumberInAnother() = runTest {
        answer(200, played("original", TitleFile.Here))
        val film = film()
        val controller = controller(film)
        controller.prepare()
        advanceUntilIdle()
        assertEquals(false, film.choose(FilmSubtitleChoice.Track(3u)))
        assertNull("On the screen already", film.choose(FilmSubtitleChoice.Track(3u)))

        answers.clear(); answer(200, played("original", TitleFile.Bob))
        controller.pick(TitleFile.Bob.id) { error("It comes") }
        advanceUntilIdle()
        assertEquals("New in this file", false, film.choose(FilmSubtitleChoice.Track(3u)))
        controller.choose(FilmQuality.P480) { }
        advanceUntilIdle()
        assertEquals("3", body(2).getValue("subtitle").jsonObject.said("track"))
    }

    @Test fun peopleWhoWatchTogetherStayWithOneFile() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, fixture("original"))
        val player = Player()
        val host = host(player, film()) { _, _ -> film() }
        try {
            assertTrue(host.launch(route)); runCurrent()
            assertEquals("One file is no choice", 0 to "Quality", host.film()!!.let { it.sources.size to it.choices })

            answers.clear(); answer(200, played("original", TitleFile.Here))
            assertTrue(host.launch(route)); runCurrent()
            assertEquals(3 to "Quality and source", host.film()!!.let { it.sources.size to it.choices })
            val asked = requests.size
            host.sharedPlayback = { true }
            assertEquals(0 to "Quality", host.film()!!.let { it.sources.size to it.choices })
            host.pickSource(TitleFile.Olive.id); runCurrent()
            assertEquals("Nobody asks for another one", asked, requests.size)

            host.sharedPlayback = { false }
            answers.clear(); answer(503, """{"status":"error","error":"busy"}""")
            host.pickSource(TitleFile.Olive.id); runCurrent()
            assertEquals(2 to "This source is not available right now.", player.preparations to host.controlProblem.value)
            advanceTimeBy(6_001)
            assertNull(host.controlProblem.value)

            answers.clear(); answer(200, played("original", TitleFile.Olive))
            host.pickSource(TitleFile.Olive.id); runCurrent()
            assertEquals(3 to null, player.preparations to host.controlProblem.value)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    /** The last time that the app asked how to play a film. It also says when it leaves one. */
    private val asked get() = body(requests.indexOfLast { it.method == "POST" })

    @Test fun whoeverWatchesWithOthersSeesTheirCut() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, played("original", TitleFile.Here))
        val player = Player()
        val host = host(player, film()) { _, before -> before?.next(media) ?: film() }
        try {
            host.inParty = { true }
            assertTrue(host.launch(route)); runCurrent()
            assertEquals("true" to 0, asked.said("together") to host.film()!!.sources.size)

            // The next film is their own again, and goes on where they were in the longer cut.
            host.inParty = { false }
            answers.clear(); answer(200, played("original", TitleFile.Olive, startsAt = 1_800.0))
            assertTrue(host.launch(route)); runCurrent()
            assertEquals(null to 3, asked.said("together") to host.film()!!.sources.size)
            assertFalse(host.playsOwnFile)

            // A party begins around it.
            host.inParty = { true }
            answers.clear(); answer(200, played("original", TitleFile.Here))
            val preparations = player.preparations
            advanceTimeBy(251); runCurrent()
            assertEquals(listOf("true", "42.0", null), listOf("together", "position", "pick").map { asked.said(it) })
            assertEquals(preparations + 1 to 42_000L, player.preparations to (host.state.value as PlaybackPlayerState.Ready).prepared.startPositionMs)
            assertTrue(host.playsOwnFile)

            val before = requests.size
            host.inParty = { false }
            advanceTimeBy(1_000)
            assertEquals("What plays goes on", before to preparations + 1, requests.size to player.preparations)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    @Test fun aPickThatIsOnItsWayGivesWayToAParty() = runTest {
        answer(200, played("original", TitleFile.Here))
        val gate = MutableStateFlow(true)
        val controller = controller(film { gate.first { it }; FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) })
        controller.prepare()
        advanceUntilIdle()
        val before = controller.state.value
        gate.value = false
        controller.pick(TitleFile.Olive.id) { error("Nobody waits for it any more") }
        runCurrent()
        controller.watchTogether(true)
        gate.value = true
        advanceUntilIdle()
        assertEquals("true" to null, asked.said("together") to asked.said("pick"))
        assertEquals(before, controller.state.value)
    }

    @Test fun anotherCutDoesNotGoOnInAPartyThatHasNone() = runTest {
        answer(200, played("original", TitleFile.Olive))
        var halted = 0
        val controller = controller(film(), halt = { halted++ })
        controller.prepare()
        advanceUntilIdle()
        val gone = "This is on Aunt Olive, which does not answer right now."
        answers.clear(); answer(422, """{"status":"error","error":"$gone"}""")
        controller.watchTogether(true)
        advanceUntilIdle()
        assertEquals(gone to 1, controller.failure.message to halted)
        assertTrue("It can be back in a while", controller.failure.userRetryable)
        val before = requests.size
        load(controller, 10, waiting = false)
        assertEquals("Nobody asks again by themselves", before, requests.size)
    }

    /** Also for a single viewer: others can join it at any time, and the channel goes on without them. */
    @Test fun aChannelPlaysTheTitlesOwnCut() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, played("original", TitleFile.Here))
        val film = film()
        val host = host(Player(), film)
        val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> }, filmCalls = film.calls,
            preparationSource = PlaybackPreparationSource { position ->
                kotlinx.coroutines.currentCoroutineContext()[FilmOpening]!!.open(position ?: 7_000) {
                    ApiResult.Success(PreparedPlayback(route, "https://ferrex.example/api/v1/stream/$media?access_token=t", 7_000, 60))
                }
            })
        val channel = ChannelExecutionContext(ChannelPlaybackContext.Personal(channelBinding(), 3, 2, personalTicket()))
        try {
            assertTrue(host.launchExecution(PlaybackExecution(channel, route, binding, MutableStateFlow(0)))); runCurrent()
            assertEquals("true" to "7.0", asked.said("together") to asked.said("position"))
            assertEquals(0 to "Quality", host.film()!!.let { it.sources.size to it.choices })
        } finally { host.close(); Dispatchers.resetMain() }
    }

    /** Its pictures are from that one. A remembered pick would begin with another scene. */
    @Test fun aPlaceThatTheViewerFoundIsInTheTitlesOwnCut() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        val found = route.copy(startPositionSeconds = 1_351.0, startOver = false)
        answer(422, """{"status":"error","error":"The file on this server is not there."}""")
        answer(200, played("original", TitleFile.Here))
        val host = host(Player(), film())
        try {
            assertTrue(host.launch(found))
            host.startsAtFoundPlace(found)
            runCurrent()
            assertTrue(host.state.value is PlaybackPlayerState.Error)
            advanceTimeBy(1_000)
            host.retry(host.launchId); runCurrent()
            assertEquals("Also when they try again", List(2) { "true" to "1351.0" }, List(2) { body(it).said("together") to body(it).said("position") })
            assertEquals(2 to 1_351_000L, requests.size to (host.state.value as PlaybackPlayerState.Ready).prepared.startPositionMs)

            // From here on they can choose.
            advanceTimeBy(251); runCurrent()
            assertEquals(3, host.film()!!.sources.size)
            answers.clear(); answer(200, played("original", TitleFile.Olive))
            host.pickSource(TitleFile.Olive.id); runCurrent()
            assertEquals(null to TitleFile.Olive.id, asked.said("together") to asked.said("pick"))
            host.startsAtFoundPlace(found)
            advanceTimeBy(1_000)
            assertFalse("It has begun long ago", host.playsOwnFile)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    /** Story knows its scenes by their time in the title's own file. */
    @Test fun anotherFileOfTheTitleHasNoStory() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, played("original", TitleFile.Olive))
        val film = film()
        val host = host(Player(), film)
        val alone = object : PlaybackContext { override val kind = PlaybackContextKind.Ordinary }
        val binding = BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> }, filmCalls = film.calls,
            preparationSource = PlaybackPreparationSource { position ->
                kotlinx.coroutines.currentCoroutineContext()[FilmOpening]!!.open(position ?: 7_000) {
                    ApiResult.Success(PreparedPlayback(route, "https://ferrex.example/api/v1/stream/$media?access_token=t", 7_000, 60))
                }
            }, onInstalled = { host.armStoryEntry(route) })
        try {
            val paused = PlaybackStartState(false, PlaybackTrackPreferences())
            assertTrue(host.launchExecution(PlaybackExecution(alone, route, binding, MutableStateFlow(0), paused))); runCurrent()
            assertEquals("Whoever asked for it has to hear that", true to true, host.storySourcePin.let { it.retired to (it.entry != null) })
            for ((file, known) in listOf(TitleFile.Here to true, TitleFile.Bob to false, TitleFile.Here to true)) {
                answers.clear(); answer(200, played("original", file))
                host.pickSource(file.id); runCurrent()
                assertEquals("$file", file.id to known, host.playingFile to !host.storySourcePin.retired)
            }
        } finally { host.close(); Dispatchers.resetMain() }
    }

    /** A remembered pick would show another scene at the same time. */
    @Test fun aReplayedMomentIsFromTheFileThatPlayed() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, played("original", TitleFile.Here))
        val host = host(Player(), film()) { _, before -> before?.next(media) ?: film() }
        try {
            assertTrue(host.launch(route)); runCurrent()
            val source = ExcerptSource({ true }, film().calls) { error("Nobody opens it here") }
            for (own in listOf(true, false, true)) {
                val moment = host.filmAgain(route, source, null, own)!!
                moment.open(60_000) { ApiResult.Success(PreparedPlayback(route, "https://ferrex.example/", 60_000, 60)) }
                assertEquals("true".takeIf { own } to "60.0", asked.said("together") to asked.said("position"))
            }
        } finally { host.close(); Dispatchers.resetMain() }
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
        var moves = 0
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
        override fun moved() { moves++ }
        override fun listen(events: SessionPlayer.Events) { this.events = events }
        override fun release() = Unit
    }

    private fun TestScope.host(player: Player, film: FilmOpening, networks: Flow<*> = emptyFlow<Any>(), viewer: () -> String = { "" },
        openFilm: (PlaybackRouteContract, FilmOpening?) -> FilmOpening = { _, _ -> film }) = PlaybackSessionHost(
        { BoundPlaybackSession(transport, addresses, null, null, { true }, {}, {}, { _, _ -> }, sessionKey = viewer(), filmCalls = film.calls) },
        MutableStateFlow(0), { player }, ownerScope = backgroundScope, openFilm = openFilm, networks = networks)

    @Test fun anotherNetworkGetsTheOriginalFirst() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, fixture("original")); answer(200, fixture("converted"))
        val player = Player()
        val networks = MutableStateFlow("mobile")
        val host = host(player, film(), networks)
        try {
            assertTrue(host.launch(route)); runCurrent()
            load(5, waiting = true) { player.events.loading(it) }
            assertEquals("8000000", body(1).getValue("connection").jsonPrimitive.content)
            networks.value = "home"
            runCurrent()
            load(1, waiting = false) { player.events.loading(it) }
            assertEquals(3 to 1, requests.size to player.moves)
            assertNull(body(2)["connection"])
        } finally { host.close(); Dispatchers.resetMain() }
    }

    @Test fun whatAFilmShowedIsForTheNextOneOfTheSameViewer() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        answer(200, fixture("original"))
        val opened = mutableListOf<FilmOpening>()
        val before = mutableListOf<FilmOpening?>()
        var viewer = "one"
        val host = host(Player(), film(), viewer = { viewer }) { _, last ->
            before += last
            film().also(opened::add)
        }
        try {
            repeat(2) { assertTrue(host.launch(route)); runCurrent() }
            viewer = "two"
            assertTrue(host.launch(route)); runCurrent()
            assertEquals(listOf(null, opened[0], null), before)
        } finally { host.close(); Dispatchers.resetMain() }
    }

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

            answers.clear(); answer(200, fixture("converted").replace("00000512", "00000513"))
            assertFalse(player.events.subtitlesShown(FilmSubtitleChoice.Track(3u))); runCurrent()
            assertEquals(2 to 1, player.preparations to player.restored)
        } finally { host.close(); Dispatchers.resetMain() }
    }

    /** OkHttp's callbacks then run before a call returns, in the test's own order. */
    internal class Immediately : AbstractExecutorService() {
        override fun execute(command: Runnable) = command.run()
        override fun shutdown() = Unit
        override fun shutdownNow() = emptyList<Runnable>()
        override fun isShutdown() = false
        override fun isTerminated() = false
        override fun awaitTermination(timeout: Long, unit: TimeUnit) = true
    }
}
