package com.ferrex.android.core.channels

import com.ferrex.android.core.clientcore.ClientCoreCorpus
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import com.ferrex.connectivity.ContentRoute
import com.ferrex.connectivity.ProgrammeReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test

class HomeProgrammeArtworkTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-" + n.toString(16).padStart(12, '0')
    private val episode = CollectionMediaId("episode", id(0x401))
    private val second = CollectionMediaId("episode", id(0x402))
    private val movie = CollectionMediaId("movie", id(0x110))
    private val series = CollectionMediaId("series", id(0x201))
    private val binding = channelBinding()

    @Test fun movieAndEpisodeUseOneCheckedReadWithNoDetailOrEpisodeBundleCalls() = runBlocking {
        fun data(family: String, name: String) = Json.parseToJsonElement(
            ClientCoreCorpus.fixture(family, name).bytes.decodeToString()).jsonObject.getValue("data").jsonObject
        val reference = data("media_references", "visible_and_missing")
        val film = data("movie_reference", "detail")
        val items = JsonArray(listOf(film.getValue("items").jsonArray.single(), reference.getValue("items").jsonArray.last()))
        val server = MockWebServer()
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val body = Json.parseToJsonElement(request.body.clone().readUtf8()).jsonObject
                return MockResponse().setBody(buildJsonObject {
                    put("status", "success")
                    put("data", JsonObject(reference + mapOf("request_id" to body.getValue("request_id"), "items" to items)))
                }.toString())
            }
        }
        server.start()
        try {
            val owner = binding.copy(route = binding.route.copy(
                identity = binding.route.identity.copy(serverUrl = server.url("/").toString().trimEnd('/'),
                    accountId = id(0xacc), serverId = id(0x5e)),
                permittedLibraries = setOf(id(0xa1), id(0xa2))), policyRevision = 7, corpusRevision = 11)
            val transport = OkHttpChannelTransport({ ChannelCredentials("fixture") { true } })
            val result = transport.programmeReferences(owner, listOf(movie, episode))
            assertEquals(id(0x910), result[0].poster)
            assertEquals(series.id, result[1].route.seriesId)
            assertEquals(400uL, result[1].tmdbSeriesId)
            assertEquals(1, server.requestCount)
            val request = server.takeRequest()
            assertEquals("/api/v1/media/references:resolve", request.path)
            assertEquals("Bearer fixture", request.getHeader("Authorization"))
            val body = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
            assertEquals(reference.getValue("authority"), body.getValue("expected"))
            assertEquals(2, body.getValue("media_ids").jsonArray.size)
        } finally { server.shutdown() }
    }

    private fun read(): ChannelHomeReadState {
        val reply = homeSummaryFixture(listOf(CH_CHANNEL))
        val card = reply.cards.single()
        val current = requireNotNull(card.current)
        val cards = listOf(card.copy(current = current.copy(media_id = episode),
            next_preview = current.copy(media_id = second, occurrence_id = CH_OPERATION)),
            card.copy(channel_id = CH_SOURCE, current = current.copy(media_id = movie), next_preview = current.copy(media_id = episode)))
        return ChannelHomeReadState(ChannelHomeReadKey(binding, 1, listOf(CH_CHANNEL, CH_SOURCE)),
            supported = true, fresh = true, summaries = reply.copy(cards = cards))
    }

    private fun reference(media: CollectionMediaId, owner: String = CH_CHANNEL): ProgrammeReference {
        val parent = media == series
        val item = ContentId(ContentKind.valueOf(media.kind.uppercase()), media.id)
        val route = ContentRoute(item, owner, if (parent) null else series.id, if (parent) null else CH_SESSION)
        return ProgrammeReference(route, 999uL, if (parent) "Series" else null,
            if (parent) null else 2u, if (parent) null else 8u, if (parent) CH_DEVICE else null,
            if (parent) CH_VIEWING else null, if (media == episode) CH_MEDIA else null)
    }

    @Test fun overlapsShareOneParentAndReuseOnlyAuthorizedFactsAcrossViewports() = runTest {
        val calls = mutableListOf<List<CollectionMediaId>>()
        var active = read()
        val art = HomeProgrammeArtwork({ _, ids -> calls += ids; ids.map { reference(it) } }, { it === active },
            { _, media -> if (media == movie) ChannelMediaIdentity(null, null, null, CH_MEDIA,
                ImageRequestKey(CH_DEVICE, BrowseImageCategory.Backdrop)) else null })
        art.load(active)
        active = active.copy(key = active.key!!.copy(generation = 2))
        art.load(active)
        assertEquals(listOf(listOf(episode, second), listOf(series)), calls)
        val first = art.read(binding, episode, CanonicalSeriesKey("tmdb", 999))
        assertEquals("Series", first?.seriesTitle)
        assertEquals(CH_DEVICE, first?.posterId)
        assertEquals(ImageRequestKey(CH_MEDIA, BrowseImageCategory.Episode), first?.wideArt)
        assertEquals(ImageRequestKey(CH_VIEWING, BrowseImageCategory.Backdrop), art.read(binding, second, null)?.wideArt)
        assertNull(art.read(binding, second, CanonicalSeriesKey("tmdb", 555)))
        assertNull(art.read(channelBinding(login = "later"), episode, null))
        active = active.copy(fresh = false)
        assertNull(art.read(binding, episode, null))
    }

    @Test fun lostAuthorityWhileResolvingCannotPublishOrStartParentRead() = runTest {
        val started = CompletableDeferred<Unit>()
        val finish = CompletableDeferred<Unit>()
        var active = true
        var calls = 0
        val art = HomeProgrammeArtwork({ _, _ ->
            calls++
            started.complete(Unit)
            finish.await()
            listOf(reference(episode))
        }, { active }, { _, _ -> null })
        val pending = launch { art.load(read()) }
        started.await()
        active = false
        finish.complete(Unit)
        pending.join()
        assertEquals(1, calls)
        assertEquals(0L, art.revisions.value)
        assertNull(art.read(binding, episode, null))
    }
}
