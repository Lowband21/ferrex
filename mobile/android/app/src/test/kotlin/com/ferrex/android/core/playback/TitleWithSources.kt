package com.ferrex.android.core.playback

import android.os.Looper
import android.os.SystemClock
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.clientcore.ClientCoreCorpus
import com.ferrex.android.core.playback.cut.CutEvening
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmScreen
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import okio.Buffer
import org.robolectric.Shadows

/** The files of one title: the one that apps ask for, a longer cut that a friend shares, and a small one. */
internal enum class TitleFile(val id: String, val title: String, val cut: String, val about: String) {
    Here("a0000000-0000-4000-8000-000000000001", "This server", "1 h 56 min", "1080p · H.264 · 12 Mb/s"),
    Olive("a0000000-0000-4000-8000-0000000000a2", "Aunt Olive", "Director's cut, 2 h 11 min", "4K HDR · HEVC · 62 Mb/s"),
    Bob("a0000000-0000-4000-8000-0000000000b3", "Uncle Bob", "1 h 56 min", "720p · HEVC"),
}

private fun sources(plays: TitleFile?, fails: TitleFile?): JsonElement = JsonArray(TitleFile.entries.map { one ->
    JsonObject(listOfNotNull("file" to one.id, "name" to one.title, "cut" to one.cut, "about" to one.about,
        ("trouble" to "Does not answer").takeIf { one == fails }).associate { (name, words) -> name to JsonPrimitive(words) } +
        ("plays" to JsonPrimitive(one == plays)))
})

/** One of client-core's answers as the server gives it for this title. [startsAt] is in seconds. */
internal fun played(fixture: String, plays: TitleFile, startsAt: Double? = null, fails: TitleFile? = null, qualities: Boolean = true): String {
    val answer = Json.parseToJsonElement(ClientCoreCorpus.fixture("playback", fixture).bytes.decodeToString()).jsonObject
    val data = answer.getValue("data").jsonObject + ("sources" to sources(plays, fails)) +
        listOfNotNull(startsAt?.let { "starts_at" to JsonPrimitive(it) },
            ("qualities" to JsonArray(listOf(JsonPrimitive("original")))).takeUnless { qualities })
    return JsonObject(answer + ("data" to JsonObject(data))).toString()
}

/** Nothing plays, or only [offer] if the viewer agrees. */
internal fun refused(message: String, offer: TitleFile?): String {
    val data = listOfNotNull("reasons" to JsonArray(emptyList()), "sources" to sources(plays = null, fails = TitleFile.Olive),
        offer?.let { "offer" to JsonPrimitive(it.id) })
    return JsonObject(mapOf("status" to JsonPrimitive("error"), "error" to JsonPrimitive(message), "data" to JsonObject(data.toMap()))).toString()
}

/**
 * The title in front of one player. The host, its film and the shared rules are the real ones. The server answers in place,
 * as the test tells it to, and the decoder is in the test's hands.
 */
internal class TitleWithSources(status: Int, body: String) : AutoCloseable {
    /** What the app has asked, in order. */
    val asked = mutableListOf<JsonObject>()
    var answer = status to body
    val native = CutEvening.Native()

    private val client = OkHttpClient.Builder().dispatcher(okhttp3.Dispatcher(FilmOpeningTest.Immediately())).addInterceptor { chain ->
        chain.request().body?.let { said -> asked += Json.parseToJsonElement(Buffer().also(said::writeTo).readUtf8()).jsonObject }
        Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1).code(answer.first).message("fixture")
            .body(answer.second.toResponseBody()).build()
    }.build()
    private val film = FilmOpening(FilmPlaybackHandle(TitleFile.Here.id)) { FilmDevice(emptyList(), FilmScreen(1920u, 1080u), 2u) }
    private val transport = object : PlaybackTicketTransport {
        override suspend fun fetchTicket(mediaId: String) = ApiResult.Success(PlaybackTicket("ticket", 60))
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val host = PlaybackSessionHost({
        BoundPlaybackSession(transport, PlaybackStreamUrlFactory(ServerConfig().apply { setUrl("https://ferrex.example") }), null, null,
            { true }, {}, {}, { _, _ -> }, filmCalls = { client.newCall(it.toHttp("https://ferrex.example/".toHttpUrl())) })
    }, MutableStateFlow(0), { native.session }, ownerScope = scope, clock = SystemClock::elapsedRealtime, openFilm = { _, _ -> film })

    init {
        check(host.launch(PlaybackRouteContract(TitleFile.Here.id, "logical", BrowseMediaType.Movie, null, true, "media/movie/logical")))
        pass(0)
        if (host.state.value is PlaybackPlayerState.Ready) native.show()
    }

    fun pass(ms: Long) = Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    override fun close() {
        host.close()
        scope.cancel()
    }
}
