package com.ferrex.android.core.admin

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.ServerConfig
import java.net.InetAddress
import java.time.Instant
import java.util.Base64
import java.util.concurrent.TimeUnit
import okhttp3.Dns
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest

/** The household of `sample.rs` in ferrex-console, as its server answers. */
internal object ServerSample {
    /** A Friday, 18:58 in UTC. */
    val NOW = Instant.parse("2026-12-25T18:58:00Z").toEpochMilli()

    val health = """{"version":"0.208.0","started_at":"2026-12-21T09:00:00Z","needs":[
        {"key":"folder:/mnt/media/series-2","weight":"attention","since":"2026-12-25T18:42:00Z",
         "title":"A folder of Series does not answer",
         "detail":"/mnt/media/series-2 cannot be scanned. Its titles stay in the library for now, but they do not play.",
         "remedy":{"do":"look_again"}},
        {"key":"backup:failed","weight":"attention","since":"2026-12-24T03:00:00Z",
         "title":"The last backup could not be made",
         "detail":"The disk is full. The server tries again in an hour.",
         "remedy":{"do":"open_setting","key":"backup.folder"}}]}"""
    val well = """{"version":"0.208.0","started_at":"2026-12-21T09:00:00Z","needs":[]}"""
    /** The same, once somebody has set where browsers reach the server. */
    fun healthAt(address: String) = health.replaceFirst("{", """{"address":"$address",""")

    fun id(number: Int) = "00000000-0000-0000-0000-" + number.toString().padStart(12, '0')
    fun key(number: Int) = """{"user":"${id(number)}","device":"${id(number)}","file":"${id(number)}"}"""

    private fun viewer(number: Int, user: String, device: String, platform: String, title: String, more: String) =
        """{"key":${key(number)},"media":"${id(number)}","backdrop":"${id(number)}","user":"$user","device":"$device",
            "platform":"$platform","title":"$title","duration":7020.0,$more}"""
    val anna = viewer(1, "Anna", "Living room", "android-tv", "Arrival",
        """"position":4350.0,"plays":"Original","converted":false,"bit_rate":38000000""")
    val ben = viewer(2, "Ben", "Pixel 9", "android", "Spirited Away",
        """"position":2900.0,"plays":"1080p, HDR kept","converted":true,"why":"The connection carries 18 Mb/s",
           "speed":2.4,"bit_rate":12000000""")
    val clara = viewer(3, "Clara", "Study", "linux", "The Truman Show",
        """"position":380.0,"plays":"Sound converted","converted":false,"why":"TrueHD cannot be played there",
           "bit_rate":24000000""")
    fun playback(vararg watching: String) = """{"watching":[${watching.joinToString(",")}],"conversions":1,"room":4,
        "converters":[{"name":"Intel UHD 630","about":"","works":true,"state":"in use","films":1}],"testing":false,
        "limits":{"convert":true}}"""

    fun scan(state: String) = """{"state":"$state","since":"2026-12-25T18:56:00Z","done":312,"total":1204,
        "now":"/mnt/media/films/Paddington 2 (2017)","problems":2}"""
    fun libraries(scan: String = "null") = """{"all":[
        {"id":"${id(21)}","name":"Children","kind":"films","on":true,"folders":[{"path":"/mnt/archive/children",
         "wrong":null,"bytes":3738339534438,"disk":1}],"scan":null,"ended":[],"people":[]},
        {"id":"${id(20)}","name":"Films","kind":"films","on":true,"folders":[{"path":"/mnt/media/films",
         "wrong":null,"bytes":5607509301657,"disk":0}],"scan":$scan,"ended":[],"people":[]}],
        "disks":[{"place":"/mnt/media","size":15393162788864,"free":2638827906662}]}"""

    val which = """{"kind":"metadata","library":"1","reason":"media_match_ambiguous"}"""
    val jobs = """{"work":[
        {"kind":"scan","title":"Reading folders","running":3,"waiting":41,"later":0,"failed":0,"done":1204,
         "now":["/mnt/media/films/Arrival (2016)"]},
        {"kind":"metadata","title":"Getting details","running":6,"waiting":212,"later":0,"failed":14,"done":1204,
         "now":["/mnt/media/series/Dark/S01E04.mkv"]}],
        "failed":[{"which":$which,"title":"Getting details","library":"Films","count":14,"at":"2026-12-25T17:12:00Z",
         "about":["/mnt/media/films/The Fall/The.Fall.1080p.mkv"]}],
        "regular":[{"task":"backup","title":"Backup","help":"Copies the database.","running":false,
         "last_at":"2026-12-25T03:00:12Z","result":"Made a backup","failed":false,"next_at":"2026-12-26T03:00:00Z"}]}"""
    val idle = """{"work":[],"failed":[],"regular":[]}"""

    fun answer(data: String) = MockResponse().setBody("""{"status":"success","data":$data}""")
    fun refusal(status: Int, message: String) = MockResponse().setResponseCode(status)
        .setBody("""{"error":{"message":"$message","status":$status}}""")

    val administrator = "/users/self/permissions" to
        { answer("""{"user_id":"self","roles":[{"id":"role","name":"admin"}],"permissions":{"libraries:scan":true}}""") }

    /** Three people are watching, a scan is under way, and two things need somebody. */
    fun troubled(direct: ServerConfig? = null) = SampleServer(
        administrator,
        "/admin/health" to { answer(health) },
        "/admin/playback" to { answer(playback(anna, ben, clara)) },
        "/admin/libraries" to { answer(libraries(scan("running"))) },
        "/admin/jobs" to { answer(jobs) },
        direct = direct,
    )
}

/** A connection that only the app can use, to nobody. */
internal fun directConnection() = ServerConfig().apply {
    val link = """{"version":1,"server_id":"11111111-2222-4333-8444-555555555555",""" +
        """"endpoint_key":"${"11".repeat(32)}","addresses":["127.0.0.1:9"]}"""
    setUrl("ferrex://connect/v1/" + Base64.getUrlEncoder().withoutPadding().encodeToString(link.toByteArray()))
}

/** A server that answers by path and writes down what it was asked. The app may know it by a [direct] connection only. */
internal class SampleServer(vararg answers: Pair<String, () -> MockResponse>, private val direct: ServerConfig? = null) : AutoCloseable {
    val answers = java.util.concurrent.ConcurrentHashMap<String, () -> MockResponse>(answers.toMap())
    /** What is at its own address, where a browser finds the console. */
    @Volatile var console: () -> MockResponse = { MockResponse() }
    val asked = java.util.Collections.synchronizedList(mutableListOf<RecordedRequest>())
    private val web = MockWebServer().apply {
        dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                asked += request
                if (request.path == "/") return console()
                val path = request.path.orEmpty().removePrefix("/api/v1")
                return this@SampleServer.answers[path]?.invoke() ?: MockResponse().setResponseCode(404)
            }
        }
        start()
    }
    val address = web.url("/").toString().trimEnd('/')
    val identity = AdminIdentity(direct?.identity ?: address, "self", "session")
    private val auth = AuthInterceptor().apply { beginAuthOperation(identity.origin); setAccessToken("test-bearer") }

    fun transport(identity: AdminIdentity = this.identity): AdminTransport {
        val http = OkHttpClient.Builder().readTimeout(30, TimeUnit.SECONDS).addInterceptor(auth)
            // The name has a second address where nobody answers, as an unused IPv6 address is.
            .dns(object : Dns {
                override fun lookup(hostname: String) = listOf("127.0.0.1", "127.0.0.2").map(InetAddress::getByName)
            })
        // Takes the place of the connection, which has nobody at its other end.
        if (direct != null) http.addInterceptor { chain ->
            val request = chain.request()
            chain.proceed(request.newBuilder().url(request.url.toString().replace(direct.requireUrl(), address)).build())
        }
        return AdminTransport(http.build(), auth) { identity }
    }

    fun count(path: String, method: String = "GET") =
        synchronized(asked) { asked.count { it.path == "/api/v1$path" && it.method == method } }

    /** Requests outside of the interface. */
    fun visits(): List<RecordedRequest> = synchronized(asked) { asked.filter { !it.path!!.startsWith("/api/") } }

    override fun close() = web.shutdown()
}
