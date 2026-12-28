package com.ferrex.android.core.playback

import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test

class StoryConnectionTest {
    private val server = MockWebServer()
    private val file = "10000000-0000-4000-8000-000000000001"
    private val id = "20000000-0000-4000-8000-000000000002"
    private val client = OkHttpClient()
    @Volatile private var authorized = true
    private lateinit var api: StoryConnection

    @Before fun setup() {
        server.start()
        api = StoryConnection(server.url("/home").toString(), file, { authorized }) { client }
    }
    @After fun close() = server.shutdown()
    private fun ok(data: String) =
        server.enqueue(MockResponse().setBody("""{"status":"success","data":$data}"""))
    private fun source(enabled: Boolean) = ok("""{"file_id":"$file","enabled":$enabled,"revision":"cut","can_manage":true,"file_revision":"edition"}""")
    private fun take() = requireNotNull(server.takeRequest(1, TimeUnit.SECONDS))

    @Test fun consentReportAndPreviewUseJsonWithoutQueryStrings() = runBlocking {
        source(false)
        assertFalse(api.source().enabled)
        assertEquals("/home/api/v1/story/source/$file", take().path)
        ok("""{"enabled":true}""")
        api.setEnabled(true)
        val settings = take()
        assertEquals("PUT", settings.method)
        assertEquals("""{"enabled":true}""", settings.body.readUtf8())
        source(true)
        val active = api.source()
        assertEquals("edition", active.fileRevision)
        take()
        source(true)
        api.report(active, listOf(StoryInterval(500, 1_300)))
        val write = take()
        assertEquals("/home/api/v1/story/coverage", write.path)
        val body = Json.parseToJsonElement(write.body.readUtf8()).jsonObject
        assertEquals("cut", body.getValue("revision").jsonPrimitive.content)
        assertEquals("""{"start_ms":500,"end_ms":1300}""", body.getValue("spans").jsonArray.single().toString())
        ok("""{"reel":{"id":"$id","bytes":73,"duration_ms":12000,"clips":2,"next_offset":4,"moments":[{"until_ms":5000,"source_ms":123000,"season":1,"episode":2},{"until_ms":12000,"source_ms":900,"season":null,"episode":null}]}}""")
        val reel = api.preview(active, 51_000, StoryMode.Thread, "秘密の手紙", 2, "ja", "pt-BR").reel
        assertEquals(4, reel?.next)
        assertEquals(2, reel?.momentAt(4_999)?.episode)
        assertEquals(900L, reel?.momentAt(5_000)?.source)
        val request = take()
        assertEquals("/home/api/v1/story/preview", request.path)
        assertEquals("POST", request.method)
        val fields = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
        assertEquals("thread", fields.getValue("mode").jsonPrimitive.content)
        assertEquals("秘密の手紙", fields.getValue("query").jsonPrimitive.content)
        assertEquals("ja", fields.getValue("language").jsonPrimitive.content)
        assertEquals("pt-BR", fields.getValue("audio_language").jsonPrimitive.content)
        assertEquals("51000", fields.getValue("position_ms").jsonPrimitive.content)
        ok("""{"reel":null}""")
        assertNull(api.preview(active, 51_000, StoryMode.Recap, null, 0, null, "und").reel)
        assertFalse(take().body.readUtf8().contains("audio_language"))
        for (tag in listOf("?", "unknown", "x".repeat(33), "en_US", "ES-", "und-US", "mul")) {
            assertNull(tag.storyLanguage())
        }
        assertEquals("zh-Hant-TW", "zh-Hant-TW".storyLanguage())
    }

    @Test fun exchangeIsIndependentOfHistoryAndCappedAtTheActualRunAndCurrentLanguage() = runBlocking {
        source(false)
        val old = api.source()
        take()
        assertFalse(old.tools)
        assertTrue(runCatching { api.exchange(old, 100, 1200, null, null) }.isFailure)
        assertEquals(1, server.requestCount)
        ok("""{"file_id":"$file","enabled":false,"revision":"cut","tools":true}""")
        val current = api.source()
        take()
        assertTrue(current.tools)
        assertFalse(current.enabled)
        assertTrue(runCatching { api.markInput(current, 100) }.isFailure)
        assertTrue(runCatching { api.exchange(current, 0, 30001, null, null) }.isFailure)
        assertEquals(2, server.requestCount)
        val result = """{"reel":{"id":"$id","bytes":73,"duration_ms":1000,"clips":1,"moments":[{"until_ms":1000,"source_ms":200}]}}"""
        ok(result)
        assertEquals(1000L, api.exchange(current, 100, 1200, "fr", "de").reel?.duration)
        val request = take()
        assertEquals("/home/api/v1/story/exchange", request.path)
        assertEquals("POST", request.method)
        val fields = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
        assertEquals(setOf("file_id", "revision", "from_ms", "position_ms", "language", "audio_language"), fields.keys)
        assertEquals("cut", fields.getValue("revision").jsonPrimitive.content)
        assertEquals("100", fields.getValue("from_ms").jsonPrimitive.content)
        assertEquals("1200", fields.getValue("position_ms").jsonPrimitive.content)
        assertEquals("fr", fields.getValue("language").jsonPrimitive.content)
        assertEquals("de", fields.getValue("audio_language").jsonPrimitive.content)
        for (bad in listOf(
            result.replace("source_ms\":200", "source_ms\":99"),
            result.replace("source_ms\":200", "source_ms\":201"),
            result.replace("until_ms\":1000", "until_ms\":999"),
            result.replace("clips\":1", "clips\":1,\"next_offset\":1"),
            result.replace("clips\":1", "clips\":2"),
            result.replace("""[{"until_ms":1000,"source_ms":200}]""", "[]"),
        )) {
            ok(bad)
            assertTrue(runCatching { api.exchange(current, 100, 1200, "fr", "de") }.isFailure)
            take()
        }
        ok("""{"reel":null,"reason":"audio_unavailable"}""")
        assertTrue(api.exchange(current, 100, 1200, "fr", "de").emptyExchange().contains("audio language"))
    }

    @Test fun finderUsesThePhotographForImagesAndTheEarlierEntranceForRecovery() = runBlocking {
        val point = """{"file_id":"$file","file_revision":"cut","position_ms":4400}"""
        val still = point.replace("4400", "4950")
        ok("""{"file_id":"$file","file_revision":"cut","duration_ms":7200,"marks":[
            {"start_ms":0,"still_ms":301,"kind":"chapter"},
            {"start_ms":4400,"still_ms":4950,"kind":"dialogue"}]}""")
        val plan = api.places(5000, "fr")
        val list = take()
        assertEquals("POST", list.method)
        assertEquals("/home/api/v1/story/places", list.path)
        val fields = Json.parseToJsonElement(list.body.readUtf8()).jsonObject
        assertEquals("5000", fields.getValue("limit_ms").jsonPrimitive.content)
        assertEquals("fr", fields.getValue("language").jsonPrimitive.content)
        assertEquals(file, fields.getValue("file_id").jsonPrimitive.content)
        server.enqueue(MockResponse().setBody("jpeg").setHeader("Content-Type", "image/jpeg"))
        assertArrayEquals("jpeg".encodeToByteArray(), api.still(plan.photograph(1)))
        val image = take()
        assertEquals("POST", image.method)
        assertEquals("/home/api/v1/story/still", image.path)
        assertEquals("image/jpeg", image.getHeader("Accept"))
        assertEquals("no-cache, no-store", image.getHeader("Cache-Control"))
        assertEquals(still, image.body.readUtf8())
        ok(point)
        api.recover(plan.point(1))
        val commit = take()
        assertEquals("POST", commit.method)
        assertEquals("/home/api/v1/story/recover", commit.path)
        assertEquals(point, commit.body.readUtf8())
        for (mismatch in listOf(still, point.replace("cut", "new"), point.replace(file, id))) {
            ok(mismatch)
            assertTrue(runCatching { api.recover(plan.point(1)) }.isFailure)
            take()
        }
        authorized = false
        assertTrue(runCatching { api.still(plan.photograph(1)) }.isFailure)
        assertTrue(runCatching { api.recover(plan.point(1)) }.isFailure)
        assertEquals(6, server.requestCount)
    }

    @Test fun imageReadsRejectOversizedEmptyAndNonJpegResponsesAndMismatchedFilesBeforeDispatch() = runBlocking {
        val point = StoryPlace(file, "A", 1000)
        assertTrue(runCatching { api.still(StoryPlace(id, "A", 1000)) }.isFailure)
        assertTrue(runCatching { api.recover(StoryPlace(id, "A", 1000)) }.isFailure)
        assertTrue(runCatching { api.places(0) }.isFailure)
        assertEquals(0, server.requestCount)
        for (invalid in listOf(
            MockResponse().setBody("{}").setHeader("Content-Type", "application/json"),
            MockResponse().setBody("").setHeader("Content-Type", "image/jpeg"),
            MockResponse().setBody("x".repeat(512 * 1024 + 1)).setHeader("Content-Type", "image/jpeg"),
            MockResponse().setResponseCode(302).setHeader("Location", server.url("/other")),
        )) {
            server.enqueue(invalid)
            assertTrue(runCatching { api.still(point) }.isFailure)
        }
        assertEquals(4, server.requestCount)
    }

    @Test fun deliberateInputUsesTheAccountRevisionAndReadsTheLastCompatibleEdition() = runBlocking {
        ok("""{"anchor":null}""")
        assertNull(api.anchor())
        assertEquals("/home/api/v1/story/anchor/$file", take().path)
        val current = StorySource(file, "account", enabled = true, fileRevision = "cut", tools = true)
        ok("""{"anchor":{"file_id":"$file","file_revision":"cut","position_ms":500}}""")
        api.markInput(current, 500)
        val post = take()
        assertEquals("POST", post.method)
        assertEquals("/home/api/v1/story/anchor", post.path)
        assertEquals("""{"file_id":"$file","revision":"account","position_ms":500}""", post.body.readUtf8())
        ok("""{"anchor":{"file_id":"$id","file_revision":"earlier","position_ms":400}}""")
        assertEquals(id, api.anchor()?.file)
    }

    @Test fun personalOriginsRequireACompleteStrictlyIncreasingHalfOpenTimeline() {
        val earlier = StoryMoment(5_000, 123_000, 0, 32_767)
        val film = StoryMoment(12_000, 604_800_000)
        fun reel(vararg moments: StoryMoment) = StoryReel(id, 73, 12_000, 2, moments = moments.toList())
        assertTrue(reel().valid(0))
        assertNull(reel().momentAt(0))
        val good = reel(earlier, film)
        assertTrue(good.valid(0))
        assertNull(good.momentAt(-1))
        assertSame(earlier, good.momentAt(0))
        assertSame(earlier, good.momentAt(4_999))
        assertSame(film, good.momentAt(5_000))
        assertSame(film, good.momentAt(11_999))
        assertNull(good.momentAt(12_000))
        assertFalse(reel(film).valid(0))
        assertFalse(reel(earlier, StoryMoment(11_999, 0)).valid(0))
        for (invalid in listOf(StoryMoment(0, 10), StoryMoment(12_000, 10), StoryMoment(13_000, 10),
            StoryMoment(1_000, -1), StoryMoment(1_000, 604_800_001), StoryMoment(1_000, 0, null, 2),
            StoryMoment(1_000, 0, 1, null), StoryMoment(1_000, 0, 1, -1), StoryMoment(1_000, 0, 32_768, 1))) {
            assertFalse(reel(invalid, film).valid(0))
        }
    }

    @Test fun aSeedNamesOnlyTheSuppliedAlternativeOrAnEntirePhraseFromOneLine() {
        fun snapshot(phrases: List<String>, suggestions: ThreadList? = null) = StoryContext(
            dialogue = "available", authored = false, line = StoryQuote(28000, "Get the TRAIN at seven"),
            earlier = if (suggestions == null) StoryQuote(21000, "Find the brass—Key!") else null,
            callback = if (suggestions != null) "no_match" else null, canSearch = true, suggestions = suggestions,
            threads = ThreadList(phrases), recent = 0, canIncludeEarlier = false, includesEarlier = false)
        val unrelated = listOf("rain", "train ticket", "train seven", "seven find", "brass keys")
        assertNull(snapshot(unrelated).phrase)
        assertEquals("brass key", snapshot(unrelated + "brass key").phrase)
        assertEquals("TRAIN at", snapshot(listOf("rain", "TRAIN at")).phrase)
        val alternative = snapshot(listOf("train"), ThreadList(listOf("station clock")))
        assertEquals("station clock", alternative.phrase)
        assertEquals(listOf("train"), alternative.threads.phrases)
    }

    @Test fun knownMissExplainsOnlyTheAffectedActionAndTypedSearchStaysUseful() {
        fun snapshot(dialogue: String, canSearch: Boolean = true) = StoryContext(
            dialogue = dialogue, authored = false, callback = "no_recent_line", thread = "no_match",
            canSearch = canSearch, threads = ThreadList(emptyList()), recent = 0,
            canIncludeEarlier = false, includesEarlier = false)
        val here = snapshot("available")
        assertNotNull(here.reason(StoryMode.Callback))
        assertNotNull(here.reason(StoryMode.Recent))
        assertNull(here.reason(StoryMode.Recap))
        assertNotNull(here.reason(StoryMode.Thread))
        assertNull(here.reason(StoryMode.Thread, "compass"))
        assertNotNull(here.browseReason)
        assertNotNull(snapshot("no_track", false).reason(StoryMode.Thread, "compass"))
        assertNull(snapshot("future_status", false).searchReason)
        for (dialogue in listOf("no_track", "unsupported", "restricted", "disabled")) {
            val earlier = snapshot(dialogue)
            assertNull(earlier.searchReason)
            assertNull(earlier.reason(StoryMode.Thread, "compass"))
            assertTrue(earlier.guidance(false).contains("Type a name"))
            assertTrue(earlier.reason(StoryMode.Callback).orEmpty().contains("earlier scenes"))
        }
        val uncertain = snapshot("unavailable", false)
        assertNotNull(uncertain.reason(StoryMode.Recent))
        for (mode in StoryMode.entries.filter { it != StoryMode.Recent }) assertNull(uncertain.reason(mode))
    }

    @Test fun partialHistoryAllowsRetryWithoutPretendingThisFrameContainsDialogue() {
        fun partial(reason: String) = StoryContext(dialogue = "no_track", authored = false,
            callback = reason, thread = reason, canSearch = false, threads = ThreadList(emptyList()),
            recent = 0, canIncludeEarlier = false, includesEarlier = false, earlierUnavailable = true)
        for (missing in listOf("no_recent_line", "no_dialogue")) {
            val timed = partial(missing)
            assertTrue(timed.retry)
            assertNotNull(timed.reason(StoryMode.Recent))
            assertNotNull(timed.reason(StoryMode.Callback))
            assertNotNull(timed.reason(StoryMode.Thread))
            assertNull(timed.reason(StoryMode.Thread, "a name"))
            assertNull(timed.searchReason)
            assertNull(timed.browseReason)
            assertTrue(timed.guidance(false).contains("check again"))
        }
        val uncertain = partial("no_match")
        assertNull(uncertain.reason(StoryMode.Thread))
        assertNull(uncertain.reason(StoryMode.Callback))
    }

    @Test fun pauseContextIsBoundedReadOnlyAndTemporaryHistoryIsExplicit() = runBlocking {
        ok("""{"file_id":"$file","enabled":true,"revision":"cut","can_manage":true,"pause_context":true}""")
        val active = api.source()
        take()
        val data = """{"season":1,"episode":2,"dialogue":"available","authored":false,
            "line":{"season":1,"episode":2,"source_ms":4500,"text":"Look at the sky"},
            "earlier":{"season":1,"episode":1,"source_ms":55000,"text":"See the sky"},
            "can_search":true,"threads":{"phrases":["the sky"]},"recent_ms":5000,
            "can_include_earlier":true,"includes_earlier":false}"""
        ok(data)
        val result = api.context(active, 5000, "ja", "fr", false)
        assertEquals("See the sky", result.earlier?.text)
        assertFalse(result.earlierUnavailable)
        assertEquals("Replay last 5 seconds", result.replayLabel)
        assertFalse(result.toString().contains("sky"))
        assertFalse(result.earlier.toString().contains("sky"))
        val read = take()
        assertEquals("POST", read.method)
        assertEquals("/home/api/v1/story/context", read.path)
        val body = Json.parseToJsonElement(read.body.readUtf8()).jsonObject
        assertEquals("callback", body.getValue("mode").jsonPrimitive.content)
        assertEquals("0", body.getValue("offset").jsonPrimitive.content)
        assertEquals("null", body.getValue("query").toString())
        assertFalse(body.containsKey("include_earlier"))
        assertEquals("ja", body.getValue("language").jsonPrimitive.content)
        assertEquals("fr", body.getValue("audio_language").jsonPrimitive.content)
        for (unsafe in listOf(data.replace("4500", "5000"), data.replace("episode\":1", "episode\":3"),
            data.replace("Look at", "Look\\u202e at"), data.replace("the sky", "x".repeat(121)),
            data.replace("earlier\":false", "earlier\":true"), data.replace("5000,", "6000,"))) {
            ok(unsafe)
            assertTrue(runCatching { api.context(active, 5000, null, null, false) }.isFailure)
            take()
        }
        ok(data.replace("earlier\":false", "earlier\":true"))
        assertTrue(api.context(active, 5000, null, null, true).includesEarlier)
        assertTrue(take().body.readUtf8().contains("\"include_earlier\":true"))
        for (mode in listOf(StoryMode.Recent, StoryMode.MovieSoFar)) {
            ok("""{"reel":null}""")
            val empty = api.preview(active, 5000, mode, null, 0, null)
            assertTrue(empty.emptyMessage(mode).isNotBlank())
            assertTrue(take().body.readUtf8().contains("\"mode\":\"${mode.wire}\""))
            assertTrue(runCatching { api.preview(active, 5000, mode, null, 0, null, includeEarlier = true) }.isFailure)
        }
        ok("""{"file_id":"$file","enabled":true,"revision":"cut","can_manage":false,"pause_context":true}""")
        val pin = api.source()
        take()
        val count = server.requestCount
        assertTrue(runCatching { api.context(pin, 5000, null, null, true) }.isFailure)
        assertTrue(runCatching { api.preview(pin, 5000, StoryMode.MovieSoFar, null, 0, null) }.isFailure)
        assertTrue(runCatching { api.preview(pin, 5000, StoryMode.Recap, null, 0, null, includeEarlier = true) }.isFailure)
        assertEquals(count, server.requestCount)
    }

    @Test fun emptyPersonalPreviewsUseOnlyLocalAdviceAndSupportOlderServers() = runBlocking {
        val local = StorySource(file, "cut", true)
        suspend fun message(body: String, mode: StoryMode = StoryMode.Callback): String {
            ok(body)
            val reply = api.preview(local, 5_000, mode, null, 0, null)
            assertNull(reply.reel)
            return reply.emptyMessage(mode)
        }
        assertTrue(message("""{"reel":null,"reason":"no_coverage"}""").contains("with Story on"))
        assertTrue(message("""{"reel":null,"reason":"no_dialogue"}""").contains("Catch me up"))
        assertTrue(message("""{"reel":null,"reason":"no_recent_line"}""").contains("15 seconds"))
        assertTrue(message("""{"reel":null,"reason":"audio_unavailable"}""").contains("audio language"))
        for (mode in listOf(StoryMode.Callback, StoryMode.Recap, StoryMode.Thread)) {
            val fallback = message("""{"reel":null}""", mode)
            assertTrue(fallback.isNotBlank())
            assertEquals(fallback, message("{}", mode))
            assertEquals(fallback, message("""{"reel":null,"reason":"no_match"}""", mode))
            assertEquals(fallback, message("""{"reel":null,"reason":"private server detail"}""", mode))
        }
    }

    @Test fun onlyAnUnmatchedCallbackCanOfferValidThreadChoices() = runBlocking {
        val local = StorySource(file, "cut", true)
        val longest = "字".repeat(32)
        suspend fun choices(
            labels: String, mode: StoryMode = StoryMode.Callback, reason: String = "no_match",
        ): List<String>? {
            ok("""{"reel":null,"reason":"$reason","suggestions":{"phrases":$labels}}""")
            return api.preview(local, 5_000, mode, null, 0, null).callbackChoices(mode)
        }
        assertEquals(listOf(longest), choices("""["$longest"]"""))
        assertEquals(listOf("a", "b", "c"), choices("""["a","b","c"]"""))
        for (invalid in listOf("[]", "null", "[1]", """["a","b","c","d"]""", """["a","a"]""",
            """["a"," "]""", """["a\nb"]""", """["${longest}x"]""")) {
            assertNull(choices(invalid))
        }
        assertNull(choices("""["a"]""", reason = "no_recent_line"))
        assertNull(choices("""["a"]""", mode = StoryMode.Recap))
        assertNull(choices("""["a"]""", mode = StoryMode.Thread))
        ok("""{"reel":{"id":"$id","bytes":73,"duration_ms":12000,"clips":2},"reason":"no_match","suggestions":{"phrases":["a"]}}""")
        val playable = api.preview(local, 5_000, StoryMode.Callback, null, 0, null)
        assertEquals(id, playable.reel?.id)
        assertNull(playable.callbackChoices(StoryMode.Callback))
    }

    @Test fun threadSuggestionsAreBoundedPrivateAndUseThePausedFile() = runBlocking {
        val local = StorySource(file, "cut", true)
        ok("""{"phrases":["赤い手紙","gold watch"]}""")
        assertEquals(listOf("赤い手紙", "gold watch"), api.threads(local, 5_000, "ja", "fr"))
        val browse = take()
        assertEquals("POST", browse.method)
        assertEquals("/home/api/v1/story/threads", browse.path)
        val sent = Json.parseToJsonElement(browse.body.readUtf8()).jsonObject
        assertEquals("thread", sent.getValue("mode").jsonPrimitive.content)
        assertEquals("0", sent.getValue("offset").jsonPrimitive.content)
        assertEquals("null", sent.getValue("query").toString())
        assertEquals("5000", sent.getValue("position_ms").jsonPrimitive.content)
        assertEquals("ja", sent.getValue("language").jsonPrimitive.content)
        assertEquals("fr", sent.getValue("audio_language").jsonPrimitive.content)
        for (invalid in listOf("""["1","2","3","4","5","6","7"]""", """["${"字".repeat(33)}"]""",
            """[" "]""", """["name","name"]""")) {
            ok("""{"phrases":$invalid}""")
            assertTrue(runCatching { api.threads(local, 5_000, null, null) }.isFailure)
        }
    }

    @Test fun changedRevisionAndOversizedOrInvalidRepliesFailClosed() = runBlocking {
        val source = StorySource(file, "cut", true)
        ok("""{"file_id":"$file","enabled":true,"revision":"replacement"}""")
        assertTrue(runCatching { api.report(source, listOf(StoryInterval(0, 100))) }.isFailure)
        server.enqueue(MockResponse().setBody("a".repeat(16_385)))
        assertTrue(runCatching { api.source() }.isFailure)
        ok("""{"reel":{"id":"$id","bytes":31,"duration_ms":90001,"clips":1}}""")
        assertTrue(runCatching { api.preview(source, 500, StoryMode.Recap, null, 0, null) }.isFailure)
        ok("""{"reel":{"id":"$id","bytes":31,"duration_ms":12000,"clips":1,"next_offset":4}}""")
        assertTrue(runCatching { api.preview(source, 500, StoryMode.Thread, "x", 4, null) }.isFailure)
        assertTrue(runCatching { api.preview(source, 500, StoryMode.Thread, "字".repeat(171), 0, null) }.isFailure)
        assertEquals(4, server.requestCount)
    }

    @Test fun absentManagementGrantAndPinSessionsCannotWriteSettingsOrPlayEdits() = runBlocking {
        val edit = SavedStoryEdit(id, "Test edit", 1_000, 0, 0, 0)
        for (extra in listOf("", ""","can_manage":false""")) {
            ok("""{"file_id":"$file","enabled":true,"revision":"cut"$extra}""")
            val snapshot = api.source()
            assertTrue(snapshot.enabled)
            assertFalse(snapshot.canManage)
            assertTrue(runCatching { api.setEnabled(false) }.isFailure)
            assertTrue(runCatching { api.saved() }.isFailure)
            assertTrue(runCatching { api.window(edit, 0, 0) }.isFailure)
            val window = StoryWindow(0, 1_000, null, StoryReel(id, 10, 1_000, 1))
            assertTrue(runCatching { api.checkpoint(edit, 0, window, 400) }.isFailure)
            val cut = StoryInstructions(listOf(StoryScene(0, 0, 1_000)), listOf(0))
            val manifest = StoryManifest(1, listOf(StoryEdition(StoryWork.Movie(1), "b".repeat(64), 2_000)), cut)
            assertTrue(runCatching { api.draft(snapshot, cut) }.isFailure)
            assertTrue(runCatching { api.save(snapshot, StoryReview(manifest, listOf(StoryBinding(file, "cut"))), "Name") }.isFailure)
            assertTrue(runCatching { api.export(edit) }.isFailure)
            assertTrue(runCatching { api.sceneStarts(edit) }.isFailure)
            assertTrue(runCatching { api.replayScenes(id, 1_000, 1) }.isFailure)
            assertTrue(runCatching { api.remove(edit) }.isFailure)
            assertTrue(runCatching { api.inspect(snapshot, manifest) }.isFailure)
            assertTrue(runCatching { api.compare(snapshot, manifest) }.isFailure)
        }
        assertEquals(2, server.requestCount)
    }

    @Test fun authorImportExportAndDeleteUseAPortableManifestAndLocalBindingsOnly() = runBlocking {
        source(true)
        val local = api.source()
        take()
        val cut = StoryInstructions(listOf(StoryScene(0, 100, 1_100)), listOf(0))
        val manifest = StoryManifest(1, listOf(StoryEdition(StoryWork.Movie(4), "a".repeat(64), 5_000)), cut)
        val portable = manifest.portable().decodeToString()
        val binding = """{"file_id":"$file","revision":"cut"}"""
        ok(portable)
        val checked = api.draft(local, cut)
        val draft = take()
        assertEquals("/home/api/v1/story/edits/draft", draft.path)
        val proposed = Json.parseToJsonElement(draft.body.readUtf8()).jsonObject
        assertEquals(binding, proposed.getValue("sources").jsonArray.single().toString())
        assertEquals(Json.parseToJsonElement(portable).jsonObject.getValue("instructions"), proposed.getValue("instructions"))
        ok("""{"id":"$id","name":"Bridge","duration_ms":1000,"links":0,"position_ms":0,"revision":0}""")
        val saved = api.save(local, checked, "Bridge")
        val write = take()
        assertEquals("/home/api/v1/story/edits", write.path)
        assertEquals("""{"name":"Bridge","manifest":$portable,"sources":[$binding]}""", write.body.readUtf8())
        ok(portable)
        val bytes = api.export(saved)
        assertEquals("GET", take().method)
        assertEquals(portable, bytes.decodeToString())
        assertFalse(portable.contains(file) || portable.contains("Bridge"))
        ok("""{"sources":[{"status":"exact","binding":$binding}]}""")
        val inspected = api.inspect(local, StoryManifest.decode(bytes))
        assertTrue(inspected.reviewed)
        val inspect = take()
        assertEquals("/home/api/v1/story/edits/inspect", inspect.path)
        assertEquals("""{"manifest":$portable,"files":["$file"]}""", inspect.body.readUtf8())
        ok(""""$id"""")
        api.remove(saved)
        val delete = take()
        assertEquals("DELETE", delete.method)
        assertEquals("/home/api/v1/story/edits/$id", delete.path)
        assertEquals(6, server.requestCount)
    }

    @Test fun scenePickerRejectsCallbackOnlyEntriesAndManifestSummaryMismatches() = runBlocking {
        source(true)
        api.source()
        take()
        val links = SavedStoryEdit(id, "Callbacks", 0, 1, 0, 0)
        assertTrue(runCatching { api.sceneStarts(links) }.isFailure)
        assertEquals(1, server.requestCount)
        val cut = StoryInstructions(listOf(StoryScene(0, 100, 1_100)), listOf(0, 0))
        val edit = StoryManifest(1, listOf(StoryEdition(StoryWork.Movie(4), "a".repeat(64), 5_000)), cut)
        for (wrong in listOf(SavedStoryEdit(id, "Short", 1_000, 0, 0, 0),
            SavedStoryEdit(id, "Wrong links", 2_000, 1, 0, 0))) {
            ok(edit.portable().decodeToString())
            assertTrue(runCatching { api.sceneStarts(wrong) }.isFailure)
            assertEquals("GET", take().method)
        }
        assertEquals(3, server.requestCount)
    }

    @Test fun copiedReplayMustMatchThePlayedLeaseAndNeverWidenAShortScene() = runBlocking {
        source(true)
        api.source()
        take()
        for (end in listOf(499, 1_001, 1_000)) {
            ok("""{"sources":[{"file_id":"$file","revision":"cut"}],"instructions":{"scenes":[{"source":0,"start_ms":0,"end_ms":$end}],"order":[0]}}""")
            val clips = if (end == 1_000) 2 else 1
            assertTrue(runCatching { api.replayScenes(id, 1_000, clips) }.isFailure)
            assertEquals("GET", take().method)
        }
        assertEquals(4, server.requestCount)
    }

    @Test fun comparingDifferentCutsSendsNoUnseenPermissionOrCheckpoint() = runBlocking {
        source(true)
        val local = api.source()
        take()
        val cut = StoryInstructions(listOf(StoryScene(0, 100, 1_100)), listOf(0))
        val old = StoryEdition(StoryWork.Movie(4), "a".repeat(64), 5_000)
        val manifest = StoryManifest(1, listOf(old), cut)
        val revised = StoryManifest(1, listOf(old.copy(sha256 = "c".repeat(64))), cut)
        ok("""{"sources":[{"status":"other_cut"}]}""")
        val mismatch = api.inspect(local, manifest)
        take()
        assertTrue(mismatch.needsComparison)
        assertTrue(runCatching { api.save(local, mismatch, "Attempt") }.isFailure)
        ok("""{"suggestions":[{"scene":0,"status":"matched","candidate":{"start_ms":100,"end_ms":1100}}],"revised":${revised.portable().decodeToString()}}""")
        val adapted = api.compare(local, mismatch.manifest)
        assertSame(manifest, adapted.original)
        assertEquals(revised.editions, adapted.manifest.editions)
        val compare = take()
        assertEquals("/home/api/v1/story/edits/align", compare.path)
        val sent = Json.parseToJsonElement(compare.body.readUtf8()).jsonObject
        assertEquals(setOf("source", "manifest", "target"), sent.keys)
        assertEquals(3, server.requestCount)
    }

    @Test fun resumeAllowsOnlyBoundedPrerollAndAnExactWindowEnd() {
        val entry = SavedStoryEdit(id, "Full edit", 27_000, 0, 12_000, 9)
        val reel = StoryReel(file, 300, 10_000, 2)
        fun window(start: Long, total: Long = 27_000, next: Long? = start + 10_000) =
            StoryWindow(start, total, next, reel).valid(entry, 12_000)
        assertTrue(window(12_000))
        assertTrue(window(11_501))
        assertFalse(window(11_500))
        assertFalse(window(12_001))
        assertFalse(window(12_000, 27_001))
        assertFalse(window(12_000, next = null))
        assertFalse(window(12_000, next = 22_001))
        assertFalse(SavedStoryEdit(id, "x", 0, 0, 0, 0).valid())
        assertTrue(SavedStoryEdit(id, "Callbacks", 0, 2, 0, 0).valid())
    }

    @Test fun progressUsesOnlyTheEditClockAndNeverBlindlyRetriesAStaleRevision() = runBlocking {
        source(true)
        api.source()
        take()
        val item = SavedStoryEdit(id, "Part two", 90_000, 0, 25_000, 4)
        val first = StoryWindow(25_000, 90_000, null, StoryReel(file, 100, 65_000, 2))
        val playback = StoryEditPlayback(api, item, first)
        playback.observe(14_999)
        assertFalse(playback.due(false))
        playback.observe(15_000)
        assertTrue(playback.due(false))
        ok("5")
        playback.maintain(false)
        assertEquals("""{"expected_revision":4,"reel_id":"$file","position_ms":40000}""", take().body.readUtf8())
        assertFalse(playback.due(true))
        playback.observe(15_400)
        ok("6")
        playback.maintain(true)
        assertEquals("""{"expected_revision":5,"reel_id":"$file","position_ms":40400}""", take().body.readUtf8())
        assertNull(playback.finish(false))
        assertEquals(3, server.requestCount)
        playback.observe(16_000)
        server.enqueue(MockResponse().setResponseCode(409))
        assertTrue(runCatching { playback.finish(false) }.isFailure)
        assertEquals(4, server.requestCount)
        assertEquals("""{"expected_revision":6,"reel_id":"$file","position_ms":41000}""", take().body.readUtf8())
    }

    @Test fun anEditHandoffRejectsAnOverlappingReplacementWindow() = runBlocking {
        source(true)
        api.source()
        take()
        val item = SavedStoryEdit(id, "My edit", 80_000, 0, 0, 0)
        val first = StoryWindow(0, 80_000, 10_000, StoryReel(file, 100, 10_000, 1))
        val playback = StoryEditPlayback(api, item, first)
        ok("""{"start_ms":9999,"total_ms":80000,"next_ms":null,"reel":{"id":"$id","bytes":6,"duration_ms":70001,"clips":1}}""")
        assertTrue(runCatching { playback.maintain(false) }.isFailure)
        assertEquals("""{"start_ms":10000,"include_unseen":true,"expected_revision":0}""", take().body.readUtf8())
        assertSame(first, playback.window)
        assertEquals(0L, playback.position)
        assertEquals(2, server.requestCount)
    }

    @Test fun sceneStepsUseExclusiveEditBoundariesAndNeverSourcePositions() {
        val reel = StoryReel(id, 45, 8_000, 3, moments = listOf(
            StoryMoment(2_500, 300_000), StoryMoment(4_000, 60_000), StoryMoment(8_000, 700_000)))
        fun target(at: Long, next: Boolean, limit: Long = 8_000) = reel.sceneTarget(at, limit, next)
        assertEquals(0L, target(2_499, false))
        assertEquals(0L, target(2_500, false))
        assertEquals(2_500L, target(4_000, false))
        assertEquals(2_500L, target(Long.MAX_VALUE, false))
        assertEquals(2_500L, target(2_499, true))
        assertEquals(4_000L, target(2_500, true))
        assertNull(target(4_000, true))
        assertNull(target(1, true, 2_500))
        assertNull(target(-1, true))
        assertNull(target(0, true, -1))
        assertNull(StoryReel(id, 45, 8_000, 3).sceneTarget(0, 8_000, false))
    }

    @Test fun primedBytesStillRequireFreshAuthorizationAtHandoff() {
        fun slice(body: String) = MockResponse().setResponseCode(206).setBody(body)
            .setHeader("Content-Type", "video/mp4").setHeader("Content-Range", "bytes 0-${body.lastIndex}/6")
        for (reply in listOf(slice("a"), slice("x"), MockResponse().setResponseCode(403))) {
            val reader = api.open(StoryReel(id, 6, 1_000, 1))
            server.enqueue(slice("abcdef"))
            reader.prime()
            assertEquals("bytes=0-5", take().getHeader("Range"))
            server.enqueue(reply)
            val bytes = runCatching { reader.range(0, 5) }.getOrNull()
            if (server.requestCount == 2) assertEquals("abcdef", bytes?.decodeToString())
            else { assertNull(bytes); assertFalse(reader.current()) }
            assertEquals("bytes=0-0", take().getHeader("Range"))
            reader.close()
        }
    }

    @Test fun oneExactMp4RangeAndNoRedirectOrEncodingFallback() {
        val reader = api.open(StoryReel(id, 74, 12_000, 1))
        fun response() = MockResponse().setResponseCode(206).setHeader("Content-Type", "video/mp4")
            .setHeader("Content-Range", "bytes 1-3/74").setBody("abc")
        server.enqueue(response())
        assertEquals("abc", reader.range(1, 3).decodeToString())
        val request = take()
        assertEquals("/home/api/v1/story/reels/$id", request.path)
        assertEquals("bytes=1-3", request.getHeader("Range"))
        assertEquals("identity", request.getHeader("Accept-Encoding"))
        for (bad in listOf(
            response().setResponseCode(200),
            response().setHeader("Content-Range", "bytes 0-2/74"),
            response().addHeader("Content-Length", "3"),
            response().setHeader("Content-Type", "text/html"),
            response().setHeader("Content-Encoding", "gzip"),
            response().setResponseCode(302).setHeader("Location", server.url("/redirect")),
        )) {
            server.enqueue(bad)
            val other = api.open(reader.reel)
            assertTrue(runCatching { other.range(1, 3) }.exceptionOrNull() is IOException)
            assertFalse(other.current())
        }
        assertTrue(runCatching { reader.range(73, 74) }.isFailure)
        authorized = false
        assertTrue(runCatching { reader.range(1, 3) }.isFailure)
        assertEquals(7, server.requestCount)
    }
}
