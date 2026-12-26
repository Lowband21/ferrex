@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.remote

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.api.*
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.library.*
import com.ferrex.android.core.playback.*
import com.ferrex.remote.core.Command
import com.ferrex.remote.core.CommandBody
import com.ferrex.remote.core.CommandResult
import com.ferrex.remote.core.From
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.RemoteContext
import com.ferrex.remote.core.Rendering
import com.ferrex.remote.core.Role
import com.ferrex.remote.core.Start
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.details.EpisodeDetails
import ferrex.files.MediaFile
import ferrex.library.*
import ferrex.media.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.nio.ByteBuffer
import java.time.Instant
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Real resolver -> admission -> captured HTTP binding -> remote adapter -> host. Only native output is fake. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, sdk = [28], application = android.app.Application::class)
class PlaybackAdmissionIntegrationTest {
    private val dispatcher = StandardTestDispatcher()
    private val fixtures = mutableListOf<Fixture>()
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun close() { fixtures.forEach { it.close() }; ContentAccessAuthority.lapse(); Dispatchers.resetMain() }

    @Test fun coldAndWarmMovieAndEpisodeLoadsUseTheSameAdmissionAndNeverRequireAnArchive() = runTest(dispatcher) {
        for (type in listOf(BrowseMediaType.Movie, BrowseMediaType.Episode)) for (warm in listOf(false, true)) {
            val f = Fixture(backgroundScope, type).also(fixtures::add)
            if (warm) f.warmArchive()
            f.adapter.command(f.load())
            settle(f) { f.prepared != null || f.results.isNotEmpty() }
            val playback = requireNotNull(f.prepared) { "type=$type warm=$warm result=${f.results} state=${f.host.state.value}" }
            assertEquals(f.file, playback.route.targetMediaId)
            assertEquals(f.media, playback.route.logicalMediaId)
            assertEquals(37_000L, playback.startPositionMs)
            assertFalse("Prepare must retain follower behavior", playback.playWhenReady)
            assertEquals(Role.FOLLOWER, f.adapter.state.session?.role)
            f.at += 1_000
            f.adapter.sample(null)
            assertEquals(CommandResult.Ok, f.results.single())
            assertEquals(Role.FOLLOWER, f.adapter.state.session?.role)
            assertEquals(Rendering.PAUSED, f.adapter.state.session?.rendering)
            assertEquals(if (warm) 0 else if (type == BrowseMediaType.Movie) 1 else 2, f.references)
            assertEquals(if (!warm && type == BrowseMediaType.Episode) 1 else 0, f.bundles)
            assertEquals(1, f.tickets)
            assertEquals(0, f.begins)
            val target = requireNotNull(f.targets.find(type, f.media))
            val local = if (type == BrowseMediaType.Episode) target.route.copy(sourceDetailRoute =
                MediaRouteArgs(BrowseMediaType.Series, f.series, f.owner, BrowseSourceSurface.LibraryGrid).toRouteString()) else target.route
            assertNotNull("The same proof admits a local route while preserving its return navigation", f.dependencies.bind(local))
            if (!warm) {
                assertTrue(f.archive.movieLibraries.isEmpty())
                assertTrue(f.archive.seriesLibraries.isEmpty())
            }
            f.close()
        }
    }

    @Test fun receivedStartAndAtEofUseActualInstalledRouteAndOneAcknowledgedWriter() = runTest(dispatcher) {
        for (from in listOf(From.Start, From.At(37_000_000u))) {
            val f = Fixture(backgroundScope, BrowseMediaType.Episode).also(fixtures::add)
            val queue = f.installQueue()
            f.adapter.command(f.load(from, Role.LEADER, Start.PLAYING))
            settle(f) { f.prepared != null }
            queue.refresh()
            assertFalse(f.host.activeRoute!!.startOver)
            f.events.ended()
            settle(f) { f.queueStartAttempts == 1 }
            assertEquals(1, f.progressWrites)
            assertEquals(1, f.progressAcks)
            assertEquals(0, f.begins)
        }
    }

    @Test fun receivedEofCannotAdvanceAfterSameLaunchReplayBackOrSameItemReplacement() = runTest(dispatcher) {
        for (replacement in listOf("replay", "back", "same_item")) {
            val f = Fixture(backgroundScope, BrowseMediaType.Episode).also(fixtures::add)
            val queue = f.installQueue()
            f.adapter.command(f.load(From.At(37_000_000u), Role.LEADER, Start.PLAYING))
            settle(f) { f.prepared != null }; queue.refresh()
            val original = f.host.launchId
            f.gateProgress = true
            f.events.ended()
            settle(f) { f.progressWrites == 1 }
            when (replacement) {
                "replay" -> { f.host.beforeLocalMutation(); f.events.activity() }
                "back" -> f.host.stopImmediately()
                else -> {
                    val target = (f.dependencies.admitVideo(f.media) as PlaybackAdmission.Ready).value
                    assertTrue(f.host.launchReceived(target, 37.0, false) is PlaybackAdmission.Ready)
                    assertNotEquals(original, f.host.launchId)
                }
            }
            f.progressRelease.countDown()
            settle(f) { f.progressAcks == 1 }
            assertEquals("late EOF must not replace $replacement", 0, f.queueStartAttempts)
        }
    }

    @Test fun rejectedTerminalAcknowledgementRetiresPlaybackWithoutStartingOrRepeatingTheWrite() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Episode).also(fixtures::add)
        val queue = f.installQueue()
        f.adapter.command(f.load(From.Start, Role.LEADER, Start.PLAYING))
        settle(f) { f.prepared != null }; queue.refresh()
        f.progressStatus = 500
        f.events.ended()
        settle(f) { f.host.activeRoute == null && f.progressWrites == 1 }
        assertFalse(f.host.dispatchControl(PlaybackControl.Next))
        assertEquals(1, f.progressWrites)
        assertEquals(0, f.progressAcks)
        assertEquals(0, f.queueStartAttempts)
        f.events.ended(); runCurrent()
        assertEquals(1, f.progressWrites)
        assertEquals(0, f.queueStartAttempts)
        assertNull(f.host.activeRoute)
    }

    @Test fun receivedFollowerEofNeverStartsAnotherSourceOrCancelsItsTransfer() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Episode).also(fixtures::add)
        val queue = f.installQueue()
        f.adapter.command(f.load())
        settle(f) { f.prepared != null }; queue.refresh()
        f.events.ended(); settle(f) { f.progressAcks == 1 }
        assertEquals(0, f.queueStartAttempts)
        assertEquals(0, f.localSelections)
        assertEquals(Role.FOLLOWER, f.adapter.state.session?.role)
        assertEquals(1, f.players)
    }

    @Test fun resolvedTargetSurvivesMetadataEvictionButCannotAuthorizeAnotherFileOwnerOrLogin() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Movie).also(fixtures::add)
        val target = (f.targets.resolve(BrowseMediaType.Movie, f.media) as PlaybackAdmission.Ready).value
        val bound = (f.dependencies.bindTarget(target) as PlaybackAdmission.Ready).value
        assertEquals(PlaybackAdmissionFailure.TargetChanged,
            (f.dependencies.bindTarget(target, target.route.copy(targetMediaId = uuid(99))) as PlaybackAdmission.Refused).failure)
        val forged = MediaRoutePersistence.decodeRouteString(target.route.sourceDetailRoute)!!.copy(libraryId = uuid(98)).toRouteString()
        assertEquals(PlaybackAdmissionFailure.TargetChanged,
            (f.dependencies.bindTarget(target, target.route.copy(sourceDetailRoute = forged)) as PlaybackAdmission.Refused).failure)
        repeat(130) { n -> f.targets.retain(target.authority, f.detail(uuid(100 + n))) }
        assertNull(f.targets.find(target.route))
        assertTrue(f.host.launchReceived(bound, 37.0, true) is PlaybackAdmission.Ready)
        settle(f) { f.prepared != null }
        f.sessions.value = f.sessions.value!!.let { it.copy(identity = it.identity.copy(loginGeneration = "replacement")) }
        assertFalse(bound.session.isCurrent())
        assertEquals(PlaybackAdmissionFailure.AuthorityChanged,
            (f.host.launchReceived(bound, 37.0, true) as PlaybackAdmission.Refused).failure)
    }

    @Test fun pausedReceivedBindingSurvivesSameLoginRegrantButFreshAdmissionRejectsOldProof() = runTest(dispatcher) {
        val f=Fixture(backgroundScope,BrowseMediaType.Movie).also(fixtures::add)
        val target=(f.targets.resolve(BrowseMediaType.Movie,f.media) as PlaybackAdmission.Ready).value
        val bound=(f.dependencies.bindTarget(target) as PlaybackAdmission.Ready).value
        assertTrue(f.host.launchReceived(bound,37.0,true) is PlaybackAdmission.Ready)
        settle(f) {f.prepared!=null}
        val before=ContentAccessAuthority.state.value
        ContentAccessAuthority.publish(before.serverUrl,before.userId,before.snapshot!!.copy(policyRevision=2,corpusRevision=2),before.epoch+1)
        assertTrue("retained native binding follows the same permitted login",bound.session.isCurrent())
        assertTrue("new admission still resolves a current target",f.dependencies.bindTarget(target) is PlaybackAdmission.Refused)
        ContentAccessAuthority.publish(before.serverUrl,before.userId,before.snapshot.copy(permittedLibraryIds=emptyList()),before.epoch+2)
        assertFalse("affirmative removal ends retained permission",bound.session.isCurrent())
    }

    @Test fun installedPausedLoadSurvivesRegrantButUninstalledProofAndRemovedLibraryDoNot() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Movie).also(fixtures::add)
        val target = (f.targets.resolve(BrowseMediaType.Movie, f.media) as PlaybackAdmission.Ready).value
        val installed = (f.dependencies.bindTarget(target) as PlaybackAdmission.Ready).value
        val pending = (f.dependencies.bindTarget(target) as PlaybackAdmission.Ready).value
        assertTrue(f.host.launchReceived(installed, 37.0, true) is PlaybackAdmission.Ready)
        settle(f) { f.prepared != null }
        val generation = f.host.nativeGeneration
        val old = ContentAccessAuthority.state.value
        ContentAccessAuthority.lapse(); runCurrent()
        assertNotNull(f.host.activeRoute)
        assertFalse(installed.session.isCurrent())
        ContentAccessAuthority.publish(old.serverUrl, old.userId,
            old.snapshot!!.copy(policyRevision = 9, corpusRevision = 20), old.epoch + 1)
        runCurrent()
        assertTrue(installed.session.isCurrent())
        assertFalse(pending.session.isCurrent())
        assertEquals(generation, f.host.nativeGeneration)
        assertEquals(1, f.players)
        assertEquals(1, f.tickets)
        ContentAccessAuthority.publish(old.serverUrl, old.userId,
            old.snapshot!!.copy(policyRevision = 10, permittedLibraryIds = emptyList()), old.epoch + 2)
        assertFalse(installed.session.isCurrent())
    }


    @Test fun revokedAuthorityDuringMetadataReadCannotBindOrStartANativePlayer() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Movie).also(fixtures::add)
        f.onReference = { ContentAccessAuthority.lapse() }
        f.adapter.command(f.load())
        settle(f) { f.results.isNotEmpty() }
        assertEquals(CommandResult.Err(PlaybackAdmissionFailure.AuthorityChanged.message), f.results.single())
        assertEquals(0, f.players)
        assertEquals(0, f.tickets)
        assertNull(f.host.activeRoute)
    }

    @Test fun metadataOutageIsTypedAndDoesNotProbeAnUnrelatedMediaKind() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Movie).also(fixtures::add)
        f.referenceStatus = 503
        f.adapter.command(f.load())
        settle(f) { f.results.isNotEmpty() }
        assertEquals(CommandResult.Err(PlaybackAdmissionFailure.MetadataUnavailable.message), f.results.single())
        assertEquals(1, f.references)
        assertEquals(0, f.players)
    }

    @Test fun disposedDependenciesCannotDispatchEvenAColdMetadataRequest() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Movie).also(fixtures::add)
        f.dependencies.close()
        assertEquals(PlaybackAdmissionFailure.AuthorityChanged,
            (f.dependencies.admitVideo(f.media) as PlaybackAdmission.Refused).failure)
        assertEquals(0, f.references)
        assertEquals(0, f.players)
    }

    @Test fun serviceRefusalIsDistinctFromMetadataAndCannotBeReportedAsAStartedLoad() = runTest(dispatcher) {
        val f = Fixture(backgroundScope, BrowseMediaType.Movie, service = false).also(fixtures::add)
        f.adapter.command(f.load())
        settle(f) { f.results.isNotEmpty() }
        assertEquals(CommandResult.Err(PlaybackAdmissionFailure.ServiceUnavailable.message), f.results.single())
        assertEquals(1, f.references)
        assertEquals(0, f.tickets)
        assertEquals(0, f.players)
        assertNull(f.host.activeRoute)
    }

    private suspend fun TestScope.settle(f: Fixture, done: () -> Boolean) {
        repeat(1000) {
            runCurrent()
            if (f.prepared == null) f.adapter.sample(null)
            if (done()) return
            withContext(Dispatchers.IO) { Thread.sleep(5) }
        }
        fail("Playback admission did not settle: ${f.type} refs=${f.references} tickets=${f.tickets} state=${f.host.state.value}")
    }

    private inner class Fixture(parent: CoroutineScope, val type: BrowseMediaType, service: Boolean = true) : AutoCloseable {
        private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]))
        val server = MockWebServer().apply { start() }
        val origin = server.url("/").toString().trimEnd('/')
        val account = uuid(1); val owner = uuid(2); val media = uuid(3); val file = uuid(4); val series = uuid(5); val season = uuid(6)
        val auth = AuthInterceptor().apply { beginAuthOperation(origin); setAccessToken("fixture-bearer") }
        val sessions = MutableStateFlow<SignedInSession?>(testSession(origin, CurrentUser(account, "Fixture"), loginGeneration = "fixture-login"))
        var archive = LibraryRepositoryState()
        val targets: PlaybackTargetAdmission
        val dependencies: PlaybackSessionDependencies
        var prepared: com.ferrex.android.core.playback.PreparedPlayback? = null
        var players = 0
        lateinit var events: SessionPlayer.Events
        var queueStartAttempts = 0
        var localSelections = 0
        @Volatile var progressWrites = 0
        @Volatile var progressAcks = 0
        @Volatile var gateProgress = false
        @Volatile var progressStatus = 204
        val progressRelease = CountDownLatch(1)
        var at = 1L
        @Volatile var references = 0
        @Volatile var bundles = 0
        @Volatile var tickets = 0
        @Volatile var begins = 0
        @Volatile var referenceStatus = 200
        @Volatile var onReference: () -> Unit = {}
        val results = mutableListOf<CommandResult>()
        val host = PlaybackSessionHost(bind = { error("A received load must carry its bound target") },
            changes = ContentAccessAuthority.state, ownerScope = scope, requestService = { service }, makePlayer = {
                players++
                object : SessionPlayer {
                    override val media3: androidx.media3.common.Player? = null
                    override val positionMs get() = prepared?.startPositionMs ?: 0L
                    override val durationMs = 100_000L
                    override val playing = false
                    override fun prepare(playback: com.ferrex.android.core.playback.PreparedPlayback) { prepared = playback }
                    override fun listen(events: SessionPlayer.Events) { this@Fixture.events = events }
                    override fun release() {}
                }
            })
        val adapter: RemoteAdapter
        private var closed = false
        init {
            ContentAccessAuthority.beginSession(origin, account)
            ContentAccessAuthority.observe(origin, account, ContentAccessSnapshot(account, uuid(7), 1, 1, listOf(owner),
                Instant.now().minusSeconds(1).toString(), Instant.now().plusSeconds(300).toString()))
            val http = OkHttpClient()
            val resolver = OkHttpCollectionOccurrenceResolver(http, {
                CollectionAuthority.fromVerifiedSession(origin, account, sessions.value!!.sessionKey)?.let { CollectionCredentials(it, "fixture-bearer") }
            })
            targets = PlaybackTargetAdmission({ LibraryIndexBinding.current(sessions.value, ContentAccessAuthority.state.value) }, { archive }, resolver)
            dependencies = PlaybackSessionDependencies(sessions, ContentAccessAuthority.state, auth, scope, onProgress = { progressAcks++ }, targets = targets)
            val boot = uuid(8)
            val connection = RemoteContext("fixture", account, 1u, 1u)
            val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
            adapter = RemoteAdapter(host, scope, { clock }, { connection }, { boot }, { at }, { dependencies.admitVideo(it.id) }, {},
                { _, value -> results += value }, deviceState("Fixture", true, false, 1_000_000u, null), sampleFacts = {
                    prepared?.let { OrdinaryPlaybackFacts(host.launchId, media, at, at, 0, 37_000_000,
                        false, true, false, true, 1f, 1f, null) }
                })
            server.dispatcher = object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    assertEquals("Bearer fixture-bearer", request.getHeader("Authorization"))
                    return when (request.path) {
                        "/api/v1/media/references:resolve" -> { references++; onReference(); reference(request) }
                        "/api/v1/libraries/$owner/series-bundles:fetch" -> { bundles++; MockResponse().setBody(okio.Buffer().write(seriesBundle())) }
                        "/api/v1/stream/$file/ticket" -> { tickets++; MockResponse().setBody("""{"status":"success","data":{"access_token":"stream-fixture","expires_in":60}}""") }
                        "/api/v1/watch/viewings" -> { begins++; MockResponse().setResponseCode(500) }
                        "/api/v1/watch/progress" -> {
                            progressWrites++
                            if (gateProgress) check(progressRelease.await(5, TimeUnit.SECONDS))
                            MockResponse().setResponseCode(progressStatus)
                        }
                        else -> MockResponse().setResponseCode(404)
                    }
                }
            }
        }
        fun load(from: From = From.At(37_000_000u), role: Role = Role.FOLLOWER, start: Start = Start.PREPARE) =
            Command(uuid(10), null, CommandBody.Load(null, uuid(11), 1u, Item(media, Kind.VIDEO),
                from, start, emptyList(), role, null, null))

        fun installQueue(): PlaybackQueueBinding {
            val queue = PlaybackQueueBinding(host, read = read@ {
                val route = host.activeRoute ?: return@read null
                val now = com.ferrex.presentation.core.QueueItem(media, media, "Current", "S01 E01", null, 100_000uL, 0uL, false, false, true)
                val next = now.copy(key=uuid(90), mediaId=uuid(90), title="Next", subtitle="S01 E02")
                PlaybackQueueSnapshot(com.ferrex.presentation.core.QueueFacts(com.ferrex.presentation.core.QueueSource.SERIES,
                    "Series", media, 2u, null, next, false, upNext = null, channelNextTurn = false), listOf(now,next),
                    mapOf(next.key to route.copy(logicalMediaId=uuid(90),targetMediaId=uuid(91),startOver=true,startPositionSeconds=0.0)))
            }, start = { _, current, complete ->
                if (!current()) false else {
                    queueStartAttempts++
                    complete("Fixture records admission without starting another native source.")
                    true
                }
            })
            host.queueBinding = queue
            dependencies.captureQueueEof = queueEofCapture(host, queue) { adapter.state.session?.role == Role.FOLLOWER }
            host.onOrdinarySourceSelection = { localSelections++; adapter.localSelection() }
            return queue
        }

        fun detail(id: String = media) = DetailLoadResult.Movie(MediaRouteArgs(BrowseMediaType.Movie, id, owner, BrowseSourceSurface.LibraryGrid),
            MovieDetail(id, owner, "Fixture", null, null, null, null, null, null, emptyList(), null, null, null, file, null, DetailImageSet()))

        private fun reference(request: RecordedRequest): MockResponse {
            if (referenceStatus != 200) return MockResponse().setResponseCode(referenceStatus)
            val body = Json.parseToJsonElement(request.body.readUtf8()).jsonObject
            val requested = body.getValue("media_ids").jsonArray.single()
            val kind = type.routeValue.replaceFirstChar(Char::uppercase)
            val available = requested.jsonObject[kind]?.jsonPrimitive?.content == media
            return MockResponse().setBody(buildJsonObject { putJsonObject("data") {
                put("schema_version", 1); put("request_id", body.getValue("request_id")); put("authority", body.getValue("expected"))
                putJsonArray("items") { add(buildJsonObject {
                    put("media_id", requested); put("library_id", if (available) JsonPrimitive(owner) else JsonNull)
                    put("reference", if (!available) JsonNull else buildJsonObject { putJsonObject(kind) {
                        put("id", media); put("library_id", owner); put("title", "Fixture"); put("series_id", series)
                        putJsonObject("details") {}
                        putJsonObject("file") { put("id", file); put("library_id", owner); putJsonObject("media_id") { put(kind, media) } }
                    } })
                }) }
            } }.toString())
        }

        fun warmArchive() {
            val cache = ServerCacheScope.from(origin, account)
            archive = if (type == BrowseMediaType.Movie) LibraryRepositoryState(scope = cache, movieLibraries = listOf(
                CachedMovieLibrary(LibraryInfo(owner, "Movies", LibraryKind.Movies), MovieLibraryAccessor(moviePayload()))))
            else LibraryRepositoryState(scope = cache, seriesLibraries = listOf(CachedSeriesLibrary(LibraryInfo(owner, "Series", LibraryKind.Series),
                SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(seriesBundle()), series).getOrThrow()))))
        }
        private fun moviePayload(): List<ParsedMovieBatch> {
            val b = FlatBufferBuilder(512); val title = b.createString("Fixture"); val nativeFile = nativeFile(b)
            MovieReference.startMovieReference(b); MovieReference.addTitle(b, title); MovieReference.addFile(b, nativeFile)
            MovieReference.addLibraryId(b, UUID.fromString(owner).toFlatBufferUuid(b)); MovieReference.addId(b, UUID.fromString(media).toFlatBufferUuid(b))
            val movie = Media.createMedia(b, MediaVariant.MovieReference, MovieReference.endMovieReference(b))
            b.finish(MediaBatchData.createMediaBatchData(b, 1u, 1uL, MediaBatchData.createItemsVector(b, intArrayOf(movie))))
            return LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(b.sizedByteArray()), 1).getOrThrow()
        }
        private fun seriesBundle(): ByteArray {
            val b = FlatBufferBuilder(1024); val title = b.createString("Fixture series")
            SeriesReference.startSeriesReference(b); SeriesReference.addTitle(b, title)
            SeriesReference.addLibraryId(b, UUID.fromString(owner).toFlatBufferUuid(b)); SeriesReference.addId(b, UUID.fromString(series).toFlatBufferUuid(b))
            val parent = Media.createMedia(b, MediaVariant.SeriesReference, SeriesReference.endSeriesReference(b))
            SeasonReference.startSeasonReference(b); SeasonReference.addSeasonNumber(b, 1u)
            SeasonReference.addLibraryId(b, UUID.fromString(owner).toFlatBufferUuid(b)); SeasonReference.addSeriesId(b, UUID.fromString(series).toFlatBufferUuid(b))
            SeasonReference.addId(b, UUID.fromString(season).toFlatBufferUuid(b))
            val seasonMedia = Media.createMedia(b, MediaVariant.SeasonReference, SeasonReference.endSeasonReference(b))
            val name = b.createString("Fixture episode")
            EpisodeDetails.startEpisodeDetails(b); EpisodeDetails.addName(b, name)
            val details = EpisodeDetails.endEpisodeDetails(b); val nativeFile = nativeFile(b)
            EpisodeReference.startEpisodeReference(b); EpisodeReference.addDetails(b, details); EpisodeReference.addFile(b, nativeFile)
            EpisodeReference.addSeasonNumber(b, 1u); EpisodeReference.addEpisodeNumber(b, 1u)
            EpisodeReference.addLibraryId(b, UUID.fromString(owner).toFlatBufferUuid(b)); EpisodeReference.addSeriesId(b, UUID.fromString(series).toFlatBufferUuid(b))
            EpisodeReference.addSeasonId(b, UUID.fromString(season).toFlatBufferUuid(b)); EpisodeReference.addId(b, UUID.fromString(media).toFlatBufferUuid(b))
            val episode = Media.createMedia(b, MediaVariant.EpisodeReference, EpisodeReference.endEpisodeReference(b))
            val items = SeriesBundleData.createItemsVector(b, intArrayOf(parent, seasonMedia, episode))
            SeriesBundleData.startSeriesBundleData(b); SeriesBundleData.addItems(b, items); SeriesBundleData.addVersion(b, 1uL)
            SeriesBundleData.addSeriesId(b, UUID.fromString(series).toFlatBufferUuid(b)); b.finish(SeriesBundleData.endSeriesBundleData(b))
            return b.sizedByteArray()
        }
        private fun nativeFile(b: FlatBufferBuilder): Int {
            val name = b.createString("fixture.mkv")
            MediaFile.startMediaFile(b); MediaFile.addFilename(b, name)
            MediaFile.addId(b, UUID.fromString(file).toFlatBufferUuid(b)); return MediaFile.endMediaFile(b)
        }
        override fun close() { if (!closed) { closed = true; progressRelease.countDown(); host.close(); dependencies.close(); server.shutdown() } }
    }
    private fun uuid(n: Int) = UUID(0x1234000000004000L, Long.MIN_VALUE + n).toString()
}
