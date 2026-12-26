package com.ferrex.android.core.home

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.api.*
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.tvfocus.*
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.library.*
import ferrex.media.*
import kotlinx.coroutines.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.file.Files
import java.time.Instant
import java.util.UUID
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

class HomeFeatureStateTest {
    private suspend fun fixture(block: suspend (HomeController, SignedInSession, LibraryRepositoryState, AtomicReference<HomeResponse>, AtomicInteger) -> Unit) {
        val server = MockWebServer(); server.start()
        val origin = server.url("/").newBuilder().host("127.0.0.1").build().toString().trimEnd('/')
        val parent = Files.createTempDirectory("native-home-")
        val session = testSession(origin, CurrentUser(HOME_ACCOUNT, "fixture"), loginGeneration = "login")
        ContentAccessAuthority.beginSession(origin, HOME_ACCOUNT)
        ContentAccessAuthority.observe(origin, HOME_ACCOUNT, ContentAccessSnapshot(HOME_ACCOUNT, HOME_SERVER, 1, 1, listOf(HOME_SERVER),
            Instant.now().minusSeconds(1).toString(), Instant.now().plusSeconds(3600).toString()))
        val scope = ServerCacheScope.from(origin, HOME_ACCOUNT)
        val binding = homeBinding(origin, session.sessionKey)
        val commands = AtomicInteger()
        val first = HomeItem("movie:$HOME_COLLECTION", CollectionMediaId("movie", HOME_COLLECTION), HomeMediaType.Movie, "Server title",
            poster_iid = HOME_ACCOUNT, playback = HomePlayback(HOME_OPERATION, HomeMediaType.Movie, HomePlaybackHint.Resume),
            watch = HomeWatch(HomeWatchState.InProgress, .2f))
        val row = HomeRow("optional", HomeRowKind.Collection, "Same title", 1, false, false, HomeRowState.Ready, listOf(first), true, source = HomeSource.Catalog("1"))
        val response = AtomicReference(homeFixture(rows = listOf(
            HomeRow("continue_watching", HomeRowKind.ContinueWatching, "Continue", 0, true, false, HomeRowState.Ready, listOf(first), false, source = HomeSource.Operational),
            row,
            row.copy(row_key = "hidden", position = 2, hidden = true, state = HomeRowState.Hidden),
            row.copy(row_key = "empty", position = 3, state = HomeRowState.Empty, items = emptyList()),
            row.copy(row_key = "unavailable", position = 4, state = HomeRowState.Unavailable, items = emptyList(), unavailable_reason = "Source deleted"),
        )))
        server.dispatcher = object : Dispatcher() { override fun dispatch(request: RecordedRequest): MockResponse = when {
            request.path == "/api/v1/native-capabilities" -> homeResponse(HomeCapabilitiesWire(1, HOME_SERVER, HomeServiceVersion(1)))
            request.path == "/api/v1/home?include_hidden=true&limit=20" -> homeResponse(response.get())
            else -> { commands.incrementAndGet(); MockResponse().setResponseCode(500) }
        } }
        val controller = HomeController(OkHttpHomeTransport({ HomeCredentials("test") { true } }), HomePendingStore(parent.resolve("v1")), { it == binding && ContentAccessAuthority.isCurrent(scope) })
        controller.bind(binding)
        try {
            assertEquals(HomeActionResult.Done, controller.load().await())
            block(controller, session, repository(scope), response, commands)
        } finally { controller.close(); controller.awaitClosed(); server.shutdown(); parent.toFile().deleteRecursively(); ContentAccessAuthority.lapse() }
    }
    @Test fun actualServerRowsDriveBothNativeProjectionsWithoutLocalMembershipOrFakeTargets() = runBlocking {
        fixture { controller, session, repo, _, commands ->
            val view = HomeFeatureState.project(controller, session, repo)
            assertEquals(listOf("continue_watching", "optional", "empty", "unavailable"), view.rows.map { it.key })
            assertEquals(HOME_OPERATION, view.rows[0].items.single().openRoute!!.mediaId) // Continue action target.
            assertEquals(HOME_COLLECTION, view.rows[1].items.single().openRoute!!.mediaId) // Ordinary card identity.
            assertEquals(HOME_SERVER, view.rows[1].items.single().openRoute!!.libraryId)
            assertEquals("Server title", view.rows[1].items.single().card.title)
            assertEquals(HOME_ACCOUNT, view.rows[1].items.single().card.imageKey!!.iid)
            assertTrue(view.rows[1].subtitle.startsWith("Preview")); assertFalse(view.rows[1].subtitle.contains("all"))
            assertTrue(view.rows[2].items.isEmpty()); assertEquals("Source deleted", view.rows[3].subtitle)
            assertEquals(0, commands.get())
            assertEquals(view.rows[0].items.single().openRoute, HomeFeatureState.open(controller, session, repo, "continue_watching", "movie:$HOME_COLLECTION"))
        }
    }
    @Test fun connectionsNeedTheSameAdmittedHomeOccurrenceButNoReferenceHydration() = runBlocking {
        fixture { controller, session, repo, _, commands ->
            val scope = requireNotNull(repo.scope)
            val row = "optional"
            val key = "movie:$HOME_COLLECTION"
            val target = HomeFeatureState.open(controller, session, null, row, key, allowColdDetails = true)!!
            fun permitted(at: String = row, route: MediaRouteArgs = target, account: SignedInSession = session) =
                HomeFeatureState.isCurrentConnection(controller, account, scope, at, key, route)
            assertNull(target.libraryId)
            assertTrue(permitted())
            assertFalse(permitted("hidden"))
            assertFalse(permitted("continue_watching"))
            assertFalse(permitted(route = target.copy(mediaId = HOME_OPERATION)))
            assertFalse(permitted(route = target.copy(libraryId = HOME_ACCOUNT)))
            assertFalse(permitted(account = session.copy(authority = session.authority.copy(epoch = 99uL))))
            ContentAccessAuthority.lapse()
            assertFalse(permitted())
            assertEquals(0, commands.get())
        }
    }

    @Test fun missingRevokedAndForeignCachesCannotSupplyExecutableTargetsOrLeakOldAccountFrames() = runBlocking {
        fixture { controller, session, repo, _, commands ->
            val missing = HomeFeatureState.project(controller, session, null)
            assertNull(missing.rows.first().items.single().openRoute)
            assertTrue(missing.rows.first().items.single().card.subtitle.contains("unavailable"))
            val cold = HomeFeatureState.project(controller, session, null, allowColdDetails = true)
            val coldRoute = cold.rows.first { it.key == "optional" }.items.single().openRoute!!
            assertEquals(HOME_COLLECTION, coldRoute.mediaId)
            assertNull(coldRoute.libraryId) // Only an explicit targeted reference read may supply an owner.
            assertTrue(HomeFeatureState.isCurrentDetails(controller, session, repo, "optional", "movie:$HOME_COLLECTION", coldRoute))
            assertFalse(HomeFeatureState.isCurrentDetails(controller, session.copy(authority = session.authority.copy(epoch = 99uL)), repo, "optional", "movie:$HOME_COLLECTION", coldRoute))
            assertFalse(HomeFeatureState.isCurrentDetails(controller, session, repo, "optional", "movie:$HOME_COLLECTION", coldRoute.copy(mediaId = HOME_OPERATION)))
            assertEquals(HOME_ACCOUNT, cold.rows.first { it.key == "optional" }.items.single().card.imageKey!!.iid)
            assertTrue(HomeFeatureState.project(controller, session.copy(authority = session.authority.copy(epoch = 99uL)), null, allowColdDetails = true).rows.isEmpty())
            val foreign = repo.copy(scope = ServerCacheScope.from(session.serverUrl, HOME_COLLECTION))
            assertNull(HomeFeatureState.project(controller, session, foreign).rows.first().items.single().openRoute)
            assertTrue(HomeFeatureState.project(controller, session.copy(authority = session.authority.copy(epoch = 99uL)), repo).rows.isEmpty())
            ContentAccessAuthority.lapse()
            assertTrue(HomeFeatureState.project(controller, session, repo).rows.isEmpty())
            controller.bind(null)
            assertNull(HomeFeatureState.open(controller, session, repo, "optional", "movie:$HOME_COLLECTION"))
            assertTrue(HomeFeatureState.project(controller, session, repo).rows.isEmpty()); assertEquals(0, commands.get())
        }
    }
    @Test fun readRefreshRenameAndReorderPreserveRowItemFocusAndNeverSubmitMutations() = runBlocking {
        fixture { controller, session, repo, response, commands ->
            val first = HomeFeatureState.project(controller, session, repo).rows[1]
            val focus = TvFocusRestoreState().record(TvFocusKey("home", first.surfaceKey, first.items.single().card.stableKey))
            response.set(response.get().copy(layout_revision = 1, rows = response.get().rows.map {
                if (it.row_key == "optional") it.copy(title = "Renamed", position = 0, pinned = true)
                else if (it.row_key == "continue_watching") it.copy(position = 1, pinned = false) else it
            }))
            controller.load().await()
            val next = HomeFeatureState.project(controller, session, repo).rows.first()
            assertEquals(first.key, next.key); assertEquals(first.surfaceKey, next.surfaceKey)
            val restored = focus.restore("home", next.surfaceKey, next.items.map { it.card.stableKey }, next.items.first().card.stableKey)
            assertFalse(restored.usedFallback); assertEquals(first.items.single().card.stableKey, restored.target.item)
            assertEquals(0, commands.get())
        }
    }
    @Test fun unsupportedServerDoesNotSubstituteCachedHomeShelves() = runBlocking {
        fixture { _, session, repo, _, commands ->
            val view = HomeFeatureState.project(null, session, repo)
            assertEquals(HomeStatus.Unsupported, view.status); assertTrue(view.rows.isEmpty()); assertEquals(0, commands.get())
        }
    }
    @Test fun rowDestinationsUseCurrentServerIdentityAndRejectHiddenOrUnsupportedRows() = runBlocking {
        fixture { controller, session, repo, response, commands ->
            assertNull(HomeFeatureState.openRow(controller, session, "optional"))
            assertNull(HomeFeatureState.project(controller, session, repo).rows.first { it.key == "optional" }.destination)
            response.set(response.get().copy(rows = response.get().rows.map {
                if (it.row_key == "optional") it.copy(collection_id = HOME_COLLECTION, title = "Real collection") else it
            }))
            controller.load().await()
            val expected = HomeRowDestination.Collection(HOME_COLLECTION, "Real collection")
            assertEquals(expected, HomeFeatureState.project(controller, session, repo).rows.first { it.key == "optional" }.destination)
            assertEquals(expected, HomeFeatureState.openRow(controller, session, "optional"))
            assertNull(HomeFeatureState.openRow(controller, session, "hidden"))
            assertNull(HomeFeatureState.openRow(controller, session, "unavailable"))
            assertNull(HomeFeatureState.openRow(controller, session.copy(authority = session.authority.copy(epoch = 99uL)), "optional"))
            val row = response.get().rows.first { it.row_key == "optional" }
            assertNull(row.copy(source = HomeSource.Unsupported).destination())
            assertNull(row.copy(collection_id = HOME_ACCOUNT,
                source = HomeSource.Collection(HOME_COLLECTION, 1, Instant.now().toEpochMilli())).destination())
            assertEquals(0, commands.get())
        }
    }
    @Test fun explicitPlayCaptureRejectsChangedOccurrenceLayoutSessionAndGrant() = runBlocking {
        fixture { controller, session, repo, response, commands ->
            val itemKey = "movie:$HOME_COLLECTION"
            val capture = requireNotNull(HomeFeatureState.capturePlay(controller, session, repo, "continue_watching", itemKey))
            assertEquals(HOME_OPERATION, capture.route.mediaId)
            assertEquals(HOME_SERVER, capture.route.libraryId)
            assertTrue(HomeFeatureState.isCurrentPlay(capture, controller, session, repo))
            assertFalse(HomeFeatureState.isCurrentPlay(capture, controller, session.copy(authority = session.authority.copy(epoch = 99uL)), repo))
            response.set(response.get().copy(layout_revision = 1))
            controller.load().await()
            assertFalse(HomeFeatureState.isCurrentPlay(capture, controller, session, repo))
            val next = requireNotNull(HomeFeatureState.capturePlay(controller, session, repo, "continue_watching", itemKey))
            response.set(response.get().copy(rows = response.get().rows.map { row ->
                if (row.row_key != "continue_watching") row else row.copy(items = row.items.map {
                    it.copy(playback = HomePlayback(HOME_COLLECTION, HomeMediaType.Movie, HomePlaybackHint.Play))
                })
            }))
            controller.load().await()
            assertFalse(HomeFeatureState.isCurrentPlay(next, controller, session, repo))
            val latest = requireNotNull(HomeFeatureState.capturePlay(controller, session, repo, "continue_watching", itemKey))
            ContentAccessAuthority.lapse()
            assertFalse(HomeFeatureState.isCurrentPlay(latest, controller, session, repo))
            assertEquals(0, commands.get())
        }
    }
    @Test fun detailsIdentityNeverInventsPlayAndResumeCopyUsesSuppliedPosition() = runBlocking {
        fixture { controller, session, repo, response, commands ->
            // Home carries seconds as f32. Keep the exact value after decoding.
            val directPosition = 3723.9f.toDouble()
            response.set(response.get().copy(rows = response.get().rows.map { row -> row.copy(items = row.items.map {
                if (row.row_key == "continue_watching") it.copy(watch = it.watch?.copy(position_seconds = directPosition))
                else it.copy(playback = null)
            }) }))
            controller.load().await()
            val view = HomeFeatureState.project(controller, session, repo)
            val resume = view.rows.first().items.single()
            assertEquals("Resume · 1:02:03", resume.resumeLabel)
            assertEquals("Resume", resume.playLabel)
            assertEquals(HOME_OPERATION, resume.playRoute?.mediaId)
            val captured = requireNotNull(HomeFeatureState.capturePlay(controller, session, repo, "continue_watching", resume.card.stableKey))
            val global = com.ferrex.android.core.playback.PlaybackRouteContract(HOME_COLLECTION, HOME_OPERATION,
                captured.route.mediaType, 25.0, false, "direct")
            assertEquals(directPosition, captured.start(global).startPositionSeconds!!, 0.0)
            assertEquals(0.0, captured.copy(startSeconds = 0.0).start(global).startPositionSeconds!!, 0.0)
            val ordinary = view.rows.first { it.key == "optional" }.items.single()
            assertNotNull(ordinary.openRoute)
            assertNull(ordinary.playRoute)
            assertNull(ordinary.playLabel)
            assertNull(HomeFeatureState.capturePlay(controller, session, repo, "optional", ordinary.card.stableKey))
            assertEquals(0, commands.get())
        }
    }
    @Test fun typedContinueCaptionSeparatesServiceSubtitleWithoutChangingSharedTvCopyOrCapabilities() = runBlocking {
        fixture { controller, session, repo, response, commands ->
            val subtitle = "Episode 2 · Le retour — Details unavailable is part of this supplied title"
            response.set(response.get().copy(rows = response.get().rows.map { row -> row.copy(items = row.items.map {
                if (row.row_key == "continue_watching") it.copy(subtitle = subtitle, watch = it.watch?.copy(position_seconds = 3723.9)) else it
            }) }))
            controller.load().await()
            val available = HomeFeatureState.project(controller, session, repo).rows.first().items.single()
            assertEquals(HomeContinueCaption(ContinueDetailsAvailability.Available, subtitle), available.continueCaption)
            assertEquals(subtitle, available.card.subtitle)
            assertEquals("Resume · 1:02:03", available.resumeLabel)
            assertEquals(HOME_OPERATION, available.openRoute?.mediaId)
            assertEquals(HOME_OPERATION, available.playRoute?.mediaId)

            val unavailable = HomeFeatureState.project(controller, session, null).rows.first().items.single()
            assertEquals(HomeContinueCaption(ContinueDetailsAvailability.Unavailable, subtitle), unavailable.continueCaption)
            assertEquals("$subtitle · Details unavailable until the authorized library cache is ready", unavailable.card.subtitle)
            assertEquals(unavailable.card.subtitle, unavailable.continueCard.subtitle)
            assertEquals(available.card.stableKey, unavailable.card.stableKey)
            assertEquals(available.resumeLabel, unavailable.resumeLabel)
            assertNull(unavailable.openRoute)
            assertNull(unavailable.playRoute)
            assertEquals(0, commands.get())
        }
    }
    @OptIn(ExperimentalUnsignedTypes::class)
    private fun repository(scope: ServerCacheScope): LibraryRepositoryState {
        val builder = FlatBufferBuilder(1024)
        val media = listOf(HOME_OPERATION, HOME_COLLECTION).map { id ->
            val title = builder.createString("Cached movie")
            MovieReference.startMovieReference(builder); MovieReference.addBatchId(builder, 1u); MovieReference.addTitle(builder, title)
            MovieReference.addLibraryId(builder, UUID.fromString(HOME_SERVER).toFlatBufferUuid(builder))
            MovieReference.addId(builder, UUID.fromString(id).toFlatBufferUuid(builder))
            Media.createMedia(builder, MediaVariant.MovieReference, MovieReference.endMovieReference(builder))
        }.toIntArray()
        val items = MediaBatchData.createItemsVector(builder, media)
        val batch = MediaBatchData.createMediaBatchData(builder, 1u, 1UL, items)
        val batches = BatchFetchResponse.createBatchesVector(builder, intArrayOf(batch))
        builder.finish(BatchFetchResponse.createBatchFetchResponse(builder, batches))
        val accessor = MovieLibraryAccessor(LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(builder.sizedByteArray()).order(ByteOrder.LITTLE_ENDIAN)).getOrThrow())
        val library = LibraryInfo(HOME_SERVER, "Fixture", LibraryKind.Movies)
        return LibraryRepositoryState(scope = scope, libraries = listOf(library), movieLibraries = listOf(CachedMovieLibrary(library, accessor)))
    }
}
