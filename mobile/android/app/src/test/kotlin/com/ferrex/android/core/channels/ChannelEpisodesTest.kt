package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.decodeFromString
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelEpisodesTest {
    private val binding = channelBinding()
    private val series = QualifiedEpisodes(CanonicalSeriesKey("tmdb", 42), IncludedEpisodes.All, 6, binding.corpusRevision,
        binding.policyRevision, CollectionMediaId("series", CH_MEDIA), "Pacific", true)
    private val event = ChannelActivityEvent(CH_OPERATION, 1000, ChannelActivityKind.Played, CH_OCCURRENCE,
        CH_VIEWING, CH_TURN, CH_SOURCE, homeSummaryFixture().cards.single().current)
    private val extension = StandardDesktopChannelsCapabilityV1(1, emptyList(), independent_selection_version = 1, recent_activity_version = 1)
    private val negotiated = ChannelNegotiation(true, true)

    @Test fun inclusiveRangesNormalizeTouchingWindowsAndKeepZeroAndSkippedSeriesDistinct() {
        assertNull(episodeWindow("2", "4", "2"))
        assertNull(episodeWindow("2", "", "4"))
        assertNull(episodeWindow("2", "65536", ""))
        assertNull(episodeWindow("-", "", ""))
        assertEquals(EpisodeWindow(0, 0, 0), episodeWindow("0", "0", ""))
        assertEquals(EpisodeWindow(4), episodeWindow("4", "", ""))
        val windows = listOf(EpisodeWindow(3, 2, 5), EpisodeWindow(1, 4, 8), EpisodeWindow(2, 65535, 65535),
            EpisodeWindow(1, 1, 3), EpisodeWindow(3), EpisodeWindow(2, 65533, 65534))
        assertEquals(listOf(EpisodeWindow(1, 1, 8), EpisodeWindow(2, 65533, 65535), EpisodeWindow(3)), episodeUnion(windows).windows)
        assertNotEquals(IncludedEpisodes.All, episodeUnion(emptyList()))
        assertNull(EditingEpisodes(CH_OPERATION, series.canonical_series_key, episodeUnion(windows), "3", "1").proposal())
    }

    @Test fun serverMustEchoEveryProposedSelectionUnderTheSameGrantAndCanonicalSeries() {
        val value = episodeUnion(listOf(EpisodeWindow(2, 1, 7)))
        val edits = mapOf(series.canonical_series_key to EpisodeEdit(series.series_id!!, series.selection_revision, value))
        val draft = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()), edits)
        val preview = previewResult(binding, draft.request)
        val row = series.copy(selection = value)
        fun valid(vararg rows: QualifiedEpisodes) = validPreview(binding, draft, ChannelAuthoringPreview.Personal(preview, rows.toList()))
        assertTrue(valid(row))
        assertTrue(valid(row.copy(series_id = CollectionMediaId("series", CH_SOURCE))))
        assertFalse(valid())
        assertFalse(valid(series))
        assertFalse(valid(row, row))
        assertFalse(valid(row.copy(canonical_series_key = CanonicalSeriesKey("tmdb", 23))))
        assertFalse(valid(row.copy(selection_revision = 8)))
        assertFalse(valid(row.copy(content_revision = 6)))
        assertFalse(valid(row.copy(policy_revision = 9)))
        assertFalse(valid(row.copy(series_id = null, title = null, editable = false)))
    }

    @Test fun rerunsUseOnlyAdvertisedChoicesAndRequireAPersonalStartingPoint() {
        val caps = channelCapabilities()
        val personal = caps.personal_channels!!
        val defaults = ChannelPresetSourceDefaultsV1(ProgressPolicy.Independent, IndependentStart.Beginning,
            CaughtUp.Repeat, CollectionProcessing.AfterTurn)
        val reruns = ChannelPresetDescriptorV1(ChannelPresetV1.FavoriteReruns, SourceOrder.ShuffledRounds, TurnLength.OneItem, defaults)
        val advertised = extension.copy(presets = listOf(reruns))
        assertNull(advertised.reruns(caps))
        val supported = caps.copy(personal_channels = personal.copy(caught_up = listOf(CaughtUp.Wait, CaughtUp.Repeat)))
        assertEquals(reruns, advertised.reruns(supported))
        assertNull(advertised.copy(version = 2).reruns(supported))
        val draft = newPersonalDraft(supported, reruns)!!
        assertEquals("Favorite reruns", draft.title())
        assertTrue(draft.request.draft.sources.isEmpty())
        val choices = ChannelAuthoringChoices(personal.source_orders, personal.turn_lengths, personal.collection_processing,
            personal.progress_policies, personal.independent_start, supported.personal_channels!!.caught_up)
        val seed = choices.newSource(defaults)!!
        assertEquals(ProgressPolicy.Independent, seed.progress)
        assertEquals(CaughtUp.Repeat, seed.caughtUp)
        assertNull(seed.startingPoint)
        assertEquals(ProgressPolicy.Ordinary, choices.newSource(null)!!.progress)
        assertEquals(TurnLength.EpisodeCount(1), newPersonalDraft(caps.copy(personal_channels =
            personal.copy(turn_lengths = listOf("episode_count"))))!!.request.draft.turn_length)
    }

    @Test fun absentExtensionCanOnlyFallBackWhenThereAreNoEpisodeEdits() = runTest {
        val fake = FakeChannelTransport()
        var reads = 0
        fake.previewAnswer = { reads++; ChannelResult.Success(previewResult(binding, it)) }
        val draft = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))
        val edited = draft.copy(episodeEdits = mapOf(series.canonical_series_key to EpisodeEdit(series.series_id!!, 6, episodeUnion(emptyList()))))
        assertTrue(fake.reviewPersonal(binding, draft, negotiated, true) is ChannelResult.Success)
        assertTrue(fake.reviewPersonal(binding, edited, negotiated, false) is ChannelResult.Failure)
        assertTrue(fake.reviewPersonal(binding, edited, negotiated, true) is ChannelResult.Failure)
        assertEquals(1, reads)
        assertTrue(fake.mutations.isEmpty())
    }

    @Test fun lateActivityIsDroppedAndMismatchedRevisionsAreNeverPresented() = runTest {
        val fence = ChannelFeatureFence(binding, ChannelScene(2, ChannelSurface.TurnBoard, CH_CHANNEL))
        var state = ChannelFeatureState(binding, fence.scene, ChannelFeatureStatus.Ready, channelCapabilities(),
            selected = ChannelDocument.Personal(personalDefinition()))
        val delayed = CompletableDeferred<Unit>()
        val fake = FakeChannelTransport()
        val port = object : ChannelTransport by fake {
            override suspend fun activity(binding: ChannelBinding, channelId: String, cursor: String?, negotiation: ChannelNegotiation): ChannelResult<ChannelActivityPage?> {
                delayed.await()
                return ChannelResult.Success(ChannelActivityPage(1, channelId, listOf(event), null))
            }
            override suspend fun savedEpisodes(binding: ChannelBinding, channelId: String, cursor: String?, negotiation: ChannelNegotiation) =
                ChannelResult.Success(SavedEpisodePage(1, channelId, 2, listOf(series)))
        }
        val reads = ChannelProgrammeReads(port, { state }, { extension })
        assertTrue(reads.episodes(fence, 1, null) is ChannelResult.Failure)
        val result = async { reads.activity(fence, 1, null) }
        runCurrent()
        state = state.copy(scene = ChannelScene(3, ChannelSurface.Directory))
        delayed.complete(Unit)
        assertTrue(result.await() is ChannelResult.Failure)
        assertTrue(fake.mutations.isEmpty())
    }

    @Test fun wireUsesTheScopedPreviewAndEscapesOpaqueActivityCursorsExactlyOnce() = runBlocking {
        MockWebServer().use { server ->
            val session = channelBinding(server.url("/ferrex/").toString())
            val client = OkHttpChannelTransport({ ChannelCredentials("current") { true } })
            val cursor = "a+b/c==&limit=200"
            server.enqueue(channelResponse(ChannelActivityPage(1, CH_CHANNEL, listOf(event, event.copy(
                event_id = CH_SESSION, kind = ChannelActivityKind.Skipped, item = null)))))
            val history = client.activity(session, CH_CHANNEL, cursor, negotiated)
            assertNull((history as ChannelResult.Success).value!!.items.last().item)
            val url = server.takeRequest().requestUrl!!
            assertEquals("/ferrex/api/v1/channels/$CH_CHANNEL/activity", url.encodedPath)
            assertEquals(cursor, url.queryParameter("cursor"))
            assertEquals(listOf("20"), url.queryParameterValues("limit"))
            assertEquals("1", url.queryParameter("personal_channels_version"))
            assertEquals("1", url.queryParameter("collection_source_version"))
            server.enqueue(channelResponse(ChannelActivityPage(1, CH_CHANNEL, listOf(event.copy(occurrence_id = CH_TURN)))))
            assertTrue(client.activity(session, CH_CHANNEL, null, negotiated) is ChannelResult.Failure)
            server.takeRequest()
            server.enqueue(channelResponse(SavedEpisodePage(1, CH_CHANNEL, 1, listOf(series))))
            assertTrue(client.savedEpisodes(session, CH_CHANNEL, null, negotiated) is ChannelResult.Success)
            assertTrue(server.takeRequest().path!!.contains("/independent-selections?"))
            val input = PersonalPreviewRequest(draft = personalDraft())
            val edit = EpisodeEdit(series.series_id!!, 6, episodeUnion(listOf(EpisodeWindow(0), EpisodeWindow(2, 2, 5))))
            val request = EpisodePreviewRequest(preview = input, edits = listOf(edit))
            server.enqueue(channelResponse(EpisodePreviewResponse(1, preview = previewResult(session, input),
                selections = listOf(series.copy(selection = edit.selection)))))
            assertTrue(client.episodePreview(session, request, negotiated) is ChannelResult.Success)
            val sent = server.takeRequest()
            assertEquals("POST", sent.method)
            assertEquals("/ferrex/api/v1/channels/selection-preview", sent.requestUrl!!.encodedPath)
            assertEquals(request, channelRequestJson.decodeFromString<EpisodePreviewRequest>(sent.body.readUtf8()))
            assertTrue(client.activity(session, CH_CHANNEL, "bad\ncursor", negotiated) is ChannelResult.Failure)
            assertEquals(4, server.requestCount)
        }
    }
}
