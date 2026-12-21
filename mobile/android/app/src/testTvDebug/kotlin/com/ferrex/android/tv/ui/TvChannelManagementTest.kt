package com.ferrex.android.tv.ui

import android.app.Application
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.LocalActivityResultRegistryOwner
import androidx.activity.result.ActivityResultRegistryOwner
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.contract.ActivityResultContract
import androidx.core.app.ActivityOptionsCompat
import androidx.compose.ui.text.AnnotatedString
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.search.SearchMediaId
import com.ferrex.android.core.search.SearchMediaType
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.artwork.ArtworkHost
import org.robolectric.shadows.ShadowDialog
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.contentaccess.lapse
import com.ferrex.android.core.library.*
import com.ferrex.android.tv.ui.channels.*
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.theme.FerrexTheme
import java.io.File
import java.time.Duration
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvChannelManagementTest {
    private var binding = channelBinding()
    private val scope = CoroutineScope(Dispatchers.Unconfined + SupervisorJob())
    private val transport = FakeChannelTransport()
    private enum class Visit { Guide, Programme, Upcoming, Following, Preview, Find, Reorder, Empty, Saved }
    private var visit = Visit.Guide
    private val previews = object : ChannelTransport by transport {
        private val rows = List(14) { index ->
            val id = finiteTicket().media_id
            FiniteEntry(java.util.UUID(0, index + 1L).toString(), id, "Repeated title", 1_320_000, 0, id, index == 0)
        }
        private val order = ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION, CH_CHANNEL, 1,
            ChannelLineup(CH_TURN, 1, "hash", rows), 0, false, 0, 1_320_000, FiniteSessionStatus.Paused))
        private val lineup get() = ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL, 1, 1,
            FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", FinitePreviewRequest("All night", CH_CHANNEL,
                source = if (visit == Visit.Saved) FiniteSource.Proposal(CH_OPERATION)
                    else FiniteSource.Manual(rows.map { it.source_media_id })), rows, emptyList()), false))

        private fun longSession(binding: ChannelBinding): ChannelSessionDocument.Personal {
            val s = personalSession(binding)
            val turn = requireNotNull(s.current_turn)
            val another = turn.items.single().copy(occurrence_id = java.util.UUID(2, 55).toString(),
                viewing_id = java.util.UUID(3, 99).toString(), title = "Still in this turn", duration_ms = 1_320_000)
            val next = s.future.turns.single()
            val titles = List(11) { index -> next.items.single().copy(title = "Chapter ${index + 1}",
                canonical_media_key = CanonicalMediaKey.Episode("tmdb", 999, 3, index + 1), duration_ms = 1_320_000) }
            return ChannelSessionDocument.Personal(s.copy(
                current_turn = turn.copy(turn_length = TurnLength.EpisodeCount(2), items = turn.items + another),
                future = s.future.copy(turns = listOf(next.copy(items = titles, partial = true)), has_more = false)))
        }

        override suspend fun forecast(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation, limit: Int): ChannelResult<ChannelForecast> =
            if (visit == Visit.Programme) ChannelResult.Success(longSession(binding).session.future)
            else transport.forecast(binding, channelId, negotiation, limit)

        override suspend fun definition(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelDocument> =
            if (visit == Visit.Reorder || visit == Visit.Saved) ChannelResult.Success(lineup) else transport.definition(binding, channelId, negotiation)
        override suspend fun mode(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<ChannelModeResponse> =
            if (visit == Visit.Reorder || visit == Visit.Saved) ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(order)))
            else if (visit == Visit.Programme) ChannelResult.Success(ChannelModeResponse(ChannelMode(3, CH_CHANNEL, CH_DEVICE, 3), listOf(longSession(binding))))
            else if (visit == Visit.Empty) ChannelResult.Success(ChannelModeResponse(ChannelMode(0, null, null, 0), emptyList()))
            else transport.mode(binding, negotiation)
        override suspend fun session(binding: ChannelBinding, channelId: String, negotiation: ChannelNegotiation): ChannelResult<ChannelSessionDocument> =
            if (visit == Visit.Reorder || visit == Visit.Saved) ChannelResult.Success(order)
            else if (visit == Visit.Programme) ChannelResult.Success(longSession(binding))
            else transport.session(binding, channelId, negotiation)

        override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation): ChannelResult<List<ChannelDocument>> {
            if (visit == Visit.Empty) return ChannelResult.Success(emptyList())
            if (visit == Visit.Reorder || visit == Visit.Saved) return ChannelResult.Success(listOf(lineup))
            if (visit != Visit.Find) return transport.list(binding, negotiation)
            val others = List(4) { n ->
                ChannelDocument.Personal(personalDefinition().copy(id = java.util.UUID(0, n + 1L).toString(), title = "Other show $n"))
            }
            return ChannelResult.Success(listOf(ChannelDocument.Personal(personalDefinition())) + others)
        }

        override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest): ChannelResult<FiniteChannelPreview> {
            val ids = (request.source as FiniteSource.Manual).media_ids
            val rows = ids.mapIndexed { index, media ->
                FiniteEntry(java.util.UUID(1, index + 1L).toString(), media, "Feature ${index + 1}", 7_200_000, 0, media, index == 7)
            }
            return ChannelResult.Success(FiniteChannelPreview(CH_OPERATION, 1, Long.MAX_VALUE, "hash", request, rows, emptyList()))
        }
    }
    private val controller = ChannelController(previews, MemoryChannelStore(), scope, { it == binding }, object : ChannelEffects {
        override fun onPlayback(context: ChannelPlaybackContext) = error("Management cannot start playback")
        override fun onAcknowledged(binding: ChannelBinding, mutation: ChannelMutation, value: ChannelMutationValue) =
            error("No automatic writes")
    })
    private val show = ChannelSourceOption("coast", PersonalSource.Series(CollectionMediaId("series", CH_MEDIA)),
        "Coast Road", CH_CHANNEL, canonicalSeries = CanonicalSeriesKey("tmdb", 999))
    private val feature = ChannelFeatureAdapter(controller, object : ChannelSourceReader {
        override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> {
            val rows = listOfNotNull(show.takeIf { query.kind == ChannelSourceCatalogKind.Series && query.libraryId == it.libraryId })
            return ChannelResult.Success(ChannelSourcePage(binding, query, rows, rows.size, null, ChannelSourceCoverage.CachedOnly))
        }
    }, object : ChannelRuntimeFeaturePort {
        override val changes = emptyFlow<Unit>()
        override fun readState() = ChannelRuntimeReadState(true)
        override suspend fun nextTurn(expected: ChannelPlaybackContext) = error("No player")
        override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget) = error("No switch")
        override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
    }, { _, _, _ -> if (visit == Visit.Find) ChannelMediaIdentity("The Good Place", 2, 4, null) else null }, scope)
    private var visible = true
    private var playRequests = 0
    private val inspected = mutableListOf<TvChannelItemIntent>()
    private val bindings = TvChannelFeatureBindings(feature,
        playLocal = { playRequests++; true },
        nextTurn = { error("Unrequested skip") },
        details = { if (visit == Visit.Programme) inspected.add(it) else error("Unrequested detail") })
    private fun presented() = tvChannelPresentation(bindings) { visible }

    @Test fun aCoveredOrReplacedVisitCannotEditOrReplaceTheDraft() {
        try {
            controller.bind(binding)
            val directory = presented().management!!
            visible = false
            val draft = newPersonalDraft(channelCapabilities())!!
            assertFalse(directory.begin(draft))
            visible = true
            controller.open(CH_CHANNEL)
            assertFalse(directory.begin(draft))
            val board = presented().management!!
            assertEquals(CH_CHANNEL, board.currentForArtwork()?.channelId)
            visible = false
            assertNull(board.currentForArtwork())
            visible = true
            assertTrue(board.edit())
            assertNull(board.currentForArtwork())
            val form = requireNotNull(feature.snapshot().authoring) { "Select did not open the focused channel editor" }.form
            assertTrue(feature.hideEditor(form.key))
            controller.showDirectory()
            assertNull(board.currentForArtwork())
            val latest = presented().management!!
            assertFalse(latest.begin(draft))
            assertTrue(latest.resume(form.key))
            assertEquals(form.key, feature.snapshot().authoring!!.form.key)
            assertFalse(latest.discard(form.key))
            assertTrue(transport.mutations.isEmpty())
        } finally { scope.cancel() }
    }

    @Test(timeout = 60_000)
    fun remoteVisitsEachTitleInALongTurnAndCanInspectRepeatedMediaWithoutPlaying() = renderVisit(Visit.Programme)

    @Test(timeout = 60_000)
    fun openCreateKeepAndResumeFromTheTelevisionGuide() = renderVisit(Visit.Guide)

    @Test(timeout = 60_000)
    fun firstRunStartsAtTheCreationChoicesAndKeepsAnUnfinishedChannelReachable() = renderVisit(Visit.Empty)

    @Test(timeout = 60_000)
    fun replacementAndRestoreBothStartOnKeepAndRequireSeparateRemoteConfirmation() {
        val cache = verifiedTestScope(binding.origin, binding.route.identity.accountId, listOf(CH_CHANNEL))
        try {
            binding = binding.copy(route = binding.route.copy(grantKey = requireNotNull(cache.authorizationKey), epoch = cache.authorizationEpoch))
            transport.binding = binding
            renderVisit(Visit.Saved, library = LibraryRepositoryState(cache, listOf(LibraryInfo(CH_CHANNEL, "Movies", LibraryKind.Movies))))
        } finally {
            ContentAccessAuthority.lapse()
        }
    }

    @Test(timeout = 60_000)
    fun theRemoteCanInspectEveryTitleBeforeSavingAndKeepTheDraft() = renderVisit(Visit.Preview)

    @Test(timeout = 60_000)
    fun aLongOrderCanBeReviewedThroughTheLastRemovalWithoutFocusingApply() = renderVisit(Visit.Upcoming)

    @Test(timeout = 60_000)
    fun moveTheRequiredOccurrenceToTheEndAndLeaveWithoutApplying() = renderVisit(Visit.Reorder)

    @Test(timeout = 60_000)
    fun findBySeriesAndCancelASecondSearchWithoutLeavingTheGuide() = renderVisit(Visit.Find)

    @Test(timeout = 60_000)
    fun followPickerCanOpenAnExistingChannelByRemoteWithoutPlayingOrSendingAWrite() {
        val cache = verifiedTestScope(binding.origin, binding.route.identity.accountId, listOf(CH_CHANNEL))
        try {
            binding = binding.copy(route = binding.route.copy(grantKey = requireNotNull(cache.authorizationKey), epoch = cache.authorizationEpoch))
            transport.binding = binding
            transport.capability = channelCapabilities().let { it.copy(personal_channels = it.personal_channels!!.copy(follow = true)) }
            transport.followingAnswer = {
                ChannelResult.Success(FollowingResponse(listOf(FollowingMember(requireNotNull(show.canonicalSeries), CH_CHANNEL, CH_SOURCE))))
            }
            renderVisit(Visit.Following, library = LibraryRepositoryState(cache, listOf(LibraryInfo(CH_CHANNEL, "Shows", LibraryKind.Series))))
        } finally {
            ContentAccessAuthority.lapse()
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    private fun renderVisit(screenToOpen: Visit, library: LibraryRepositoryState? = null) {
        visit = screenToOpen
        // As in TvRowViewportTest, disable host tracing during Compose measure.
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        Shadows.shadowOf(activity.get().packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_LEANBACK, true)
        val clock = BroadcastFrameClock()
        val dispatcher = StandardTestDispatcher()
        val recomposer = Recomposer(dispatcher + clock)
        val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        var frame = 0L
        val root = activity.get().window.decorView
        val dialogs = mutableListOf<android.app.Dialog>()
        fun dialog(): android.app.Dialog? {
            ShadowDialog.getLatestDialog()?.takeIf { it.isShowing && it !in dialogs }?.let(dialogs::add)
            return dialogs.lastOrNull { it.isShowing }
        }
        var focusedWindow = root
        root.dispatchWindowFocusChanged(true)
        val withoutPicker = object : ActivityResultRegistryOwner {
            override val activityResultRegistry = object : ActivityResultRegistry() {
                override fun <I, O> onLaunch(requestCode: Int, contract: ActivityResultContract<I, O>,
                    input: I, options: ActivityOptionsCompat?) {
                    throw android.content.ActivityNotFoundException("TV has no document picker")
                }
            }
        }
        val artTransport = TvCoverTransport()
        val artwork = ArtworkController(CollectionAuthority(binding.origin, binding.route.identity.accountId, "session"),
            artTransport, CoroutineScope(scope.coroutineContext + dispatcher), object : ArtworkJournal {
                private var stored: ArtworkDraft? = null
                override fun load() = stored
                override fun save(draft: ArtworkDraft?) { stored = draft }
            }, current = { visible })
        fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()
        // Robolectric has no continuous vsync. Drive placement, drawing and
        // recomposition even when no screenshot is requested (see TvRowViewportTest).
        val screen = Bitmap.createBitmap(960, 540, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(screen)
        fun settle() {
            repeat(12) {
                Snapshot.sendApplyNotifications()
                dispatcher.scheduler.runCurrent()
                clock.sendFrame(++frame * 16_000_000L)
                dispatcher.scheduler.runCurrent()
                Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
                // Deliver window focus like the TV window manager, including when
                // the discard sheet returns to the editor underneath it.
                val front = dialog()?.window?.decorView ?: root
                if (front !== focusedWindow) {
                    focusedWindow.dispatchWindowFocusChanged(false)
                    front.dispatchWindowFocusChanged(true)
                    focusedWindow = front
                }
                for (panel in listOfNotNull(root, dialog()?.window?.decorView)) {
                    views(panel).forEach { it.forceLayout() }
                    panel.measure(View.MeasureSpec.makeMeasureSpec(960, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(540, View.MeasureSpec.EXACTLY))
                    panel.layout(0, 0, 960, 540)
                    panel.draw(canvas)
                }
            }
        }
        fun picture(name: String) {
            val folder = System.getenv("FERREX_CHANNEL_CAPTURE_DIR")?.let(::File) ?: return
            folder.mkdirs()
            File(folder, "tv-$name.png").outputStream().use { screen.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
        fun press(code: Int) {
            val target: android.view.Window.Callback = dialog() ?: activity.get()
            target.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            target.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            settle()
        }
        fun controls(): List<SemanticsNode> {
            fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
            val owner = views(dialog()?.window?.decorView ?: root).firstNotNullOf { view ->
                view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                    ?.invoke(view) as? SemanticsOwner
            }
            return tree(owner.rootSemanticsNode)
        }
        fun SemanticsNode.labels(): List<String> = config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        fun assertFocused(label: String) {
            val targets = controls()
                .filter { it.config.getOrNull(SemanticsProperties.Focused) == true }
                .flatMap { it.labels() }
            val state = controls().filter { it.config.getOrNull(SemanticsProperties.Focused) != null }
                .map { it.labels() to it.config.getOrNull(SemanticsProperties.Focused) }
            val front = dialog()?.window?.decorView ?: root
            assertTrue("Expected $label, got $targets, focus=${front.hasWindowFocus()}, touch=${front.isInTouchMode}, options $state",
                targets.any { it == label || it.startsWith("$label.") })
        }
        fun select(label: String) {
            val nodes = controls()
            val match = nodes.firstOrNull { node ->
                label in node.labels() &&
                    node.config.getOrNull(SemanticsActions.OnClick) != null
            } ?: error("Missing TV action $label: " + nodes.flatMap { it.labels() })
            assertTrue(match.config[SemanticsActions.OnClick].action!!.invoke())
            settle()
        }
        try {
            if (visit == Visit.Saved) transport.capability = channelCapabilities().copy(proposal_authoring = true)
            controller.bind(binding)
            if (visit == Visit.Reorder || visit == Visit.Programme || visit == Visit.Saved) controller.open(CH_CHANNEL)
            if (visit == Visit.Saved) assertTrue(presented().management!!.edit())
            if (visit == Visit.Preview) {
                val movies = List(14) { CollectionMediaId("movie", java.util.UUID(0, it + 1L).toString()) }
                val request = FinitePreviewRequest("All night", CH_CHANNEL, source = FiniteSource.Manual(movies))
                assertTrue(presented().management!!.begin(ChannelAuthoringDraft.Finite(request)))
                val key = feature.snapshot().authoring!!.form.key
                assertTrue(feature.previewCurrent(key))
                assertTrue(feature.editNavigation(key) { it.copy(reviewing = true) })
                assertTrue(feature.snapshot().authoring!!.canSave)
            }
            val cache = ServerCacheScope.from(binding.origin, binding.route.identity.accountId)
            var kept = false
            activity.get().setContent(parent = recomposer) {
                val changes = remember { feature.changes.runningFold(0L) { n, _ -> n + 1 } }
                val serial by changes.collectAsState(initial = 0L)
                val channels = remember(serial) { presented() }
                FerrexTheme {
                    // The shell already owns the selected background during a Channels visit.
                    CompositionLocalProvider(LocalSelectedBackground provides true, LocalActivityResultRegistryOwner provides withoutPicker) {
                        ArtworkHost(artwork, emptyMap(), null, remember { mutableStateMapOf() }, remote = true) {
                            Surface(color = ModernBrowseTheme.Canvas) {
                                if (visit == Visit.Upcoming) {
                                    val edit = remember {
                                        val media = finiteTicket().media_id
                                        val rows = List(30) {
                                            FiniteEntry(java.util.UUID(0, it + 1L).toString(), media,
                                                "Repeated title", 1000, 0, media, it == 2)
                                        }
                                        val base = FiniteChannelSession(CH_SESSION, CH_CHANNEL, 1, ChannelLineup(CH_TURN, 1, "hash", rows),
                                            0, false, 0, 1000, FiniteSessionStatus.Paused)
                                        UpcomingEdit(base).move(0, 1).remove(29)
                                    }
                                    TvUpcomingReview(edit, back = { kept = true }, apply = { error("Unrequested apply") })
                                } else TvChannelsScreen(channels, rememberTvFocusRestorer("guide"), emptyMap(), null, cache,
                                    onBack = {}, directoryAutoFocus = true, repository = library)
                            }
                        }
                    }
                }
            }
            activity.visible()
            settle()
            if (visit == Visit.Programme) {
                settle()
                picture("programme-committed")
                val board = requireNotNull(feature.snapshot().board).board
                assertEquals(11, board.future.single().items.size)
                val shown = requireNotNull(board.current)
                val preview = board.future.single()
                val posters = board.copy(
                    current = shown.copy(items = shown.items.mapIndexed { i, item -> item.copy(posterId = java.util.UUID(11, i.toLong()).toString()) }),
                    future = listOf(preview.copy(items = preview.items.mapIndexed { i, item -> item.copy(posterId = java.util.UUID(12, i.toLong()).toString()) })))
                val visible = setOf(preview.items.last().key)
                assertEquals(setOf(11L to 0L, 12L to 10L).map { ImageRequestKey(java.util.UUID(it.first, it.second).toString(), BrowseImageCategory.Poster) }.toSet(),
                    posters.tvProgrammePosters(visible))
                assertEquals(1, posters.copy(forecastStale = true).tvProgrammePosters(visible).size)
                val committed = controls().first { node -> node.labels().any { it.startsWith("Details for Still in this turn") } }
                assertTrue(committed.config[SemanticsActions.RequestFocus].action!!.invoke())
                settle()
                assertFocused("Details for Still in this turn")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                for (number in 1..11) {
                    press(KeyEvent.KEYCODE_DPAD_DOWN)
                    settle()
                    assertFocused("Details for Chapter $number")
                    if (number == 5) picture("programme-middle")
                }
                picture("programme-end")
                assertTrue(controls().any { node -> node.labels().any { "Fewer episodes" in it } })
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals(listOf(shown.key, preview.key), inspected.map { it.turnKey })
                assertEquals(listOf(shown.items.last().key, preview.items.last().key), inspected.map { it.item.key })
                assertTrue(transport.mutations.isEmpty())
                assertEquals(0, playRequests)
                return
            }
            if (visit == Visit.Upcoming) {
                settle()
                picture("review-begin")
                assertFocused("Keep editing")
                assertTrue(controls().any { node -> node.labels().any { it.endsWith("Previously 2") } })
                fun last() = controls().any { node -> node.labels().any { it.startsWith("Previously 30 ") } }
                assertFalse(last())
                repeat(10) {
                    if (!last()) {
                        press(KeyEvent.KEYCODE_DPAD_DOWN)
                        settle()
                    }
                }
                assertTrue(last())
                picture("review-end")
                assertFocused("Keep editing")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(kept)
                return
            }
            if (visit == Visit.Saved) {
                fun draft() = feature.snapshot().authoring!!.form.draft as ChannelAuthoringDraft.Finite
                val original = draft()
                assertFocused("Keep draft")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertFocused("Replace source…")
                picture("source-original")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFocused("Keep editing")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertNull(dialog())
                assertEquals(original, draft())
                assertFocused("Replace source…")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFocused("Keep editing")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertFocused("Replace source")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertNotNull(draft().replacing)
                assertFalse(feature.snapshot().authoring!!.canPreview)
                settle()
                picture("source-edit")
                assertFocused("Restore original source")
                press(KeyEvent.KEYCODE_DPAD_DOWN)
                press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertFocused("Movies")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(draft().request.library_id.isBlank())
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals(CH_CHANNEL, draft().request.library_id)
                press(KeyEvent.KEYCODE_DPAD_DOWN)
                settle()
                assertFocused("Add titles")
                picture("source-add")
                // Semantics still expose a full button if its last 30 pixels
                // were clipped by the scroll layer. Check the painted edge.
                val bounds = controls().first { "Add titles" in it.labels() }.boundsInRoot
                val x = bounds.right.toInt()
                val y = bounds.center.y.toInt()
                assertNotEquals("Right edge of focused action was clipped",
                    screen.getPixel(x + 6, y), screen.getPixel(x - 2, y))
                press(KeyEvent.KEYCODE_DPAD_UP)
                press(KeyEvent.KEYCODE_DPAD_UP)
                press(KeyEvent.KEYCODE_DPAD_UP)
                settle()
                assertFocused("Restore original source")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFocused("Keep editing")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertFocused("Restore source")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFocused("Replace source…")
                assertEquals(original, draft())
                assertTrue(feature.snapshot().authoring!!.canPreview)
                assertFalse(feature.snapshot().authoring!!.canSave)
                assertTrue(transport.mutations.isEmpty())
                assertEquals(0, playRequests)
                return
            }
            if (visit == Visit.Preview) {
                assertFocused("Back")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                val seen = mutableListOf<String>()
                repeat(20) {
                    if (seen.lastOrNull() != "Feature 14") {
                        val labels = controls().filter { it.config.getOrNull(SemanticsProperties.Focused) == true }
                            .flatMap { it.labels() }
                        val title = labels.firstOrNull { it.startsWith("Feature ") }
                        if (title == "Feature 8") {
                            assertTrue(labels.any { "Required" in it })
                            picture("editor-required")
                        }
                        if (title != null) seen += title
                        if (title != "Feature 14") press(KeyEvent.KEYCODE_DPAD_DOWN)
                    }
                }
                picture("editor-preview")
                assertEquals((1..14).map { "Feature $it" }, seen)
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(transport.mutations.isEmpty())
                press(KeyEvent.KEYCODE_DPAD_LEFT)
                assertFocused("Back")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFalse(feature.snapshot().authoring!!.form.navigation.reviewing)
                select("Discard")
                assertFocused("Keep editing")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertNull(dialog())
                assertEquals("All night", feature.snapshot().authoring!!.form.draft.title())
                assertTrue(transport.mutations.isEmpty())
                assertEquals(0, playRequests)
                return
            }
            if (visit == Visit.Empty) {
                picture("guide-empty")
                assertFocused("Personal channel")
                assertTrue(controls().any { "Refresh" in it.labels() })
                assertTrue(controls().any { "Back" in it.labels() })
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertFocused("Build a lineup")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(feature.snapshot().authoring?.form?.draft is ChannelAuthoringDraft.Finite)
                select("Keep draft")
                assertFocused("Continue draft")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(feature.snapshot().authoring?.form?.draft is ChannelAuthoringDraft.Finite)
                assertTrue(transport.mutations.isEmpty())
                assertEquals(0, playRequests)
                return
            }
            if (visit == Visit.Reorder) {
                select("Edit upcoming")
                assertFocused("Cancel")
                press(KeyEvent.KEYCODE_DPAD_DOWN)
                assertFocused("1. Repeated title. Required · 22:00")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertFocused("Done")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertFocused("Later")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertFocused("Move to end")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                repeat(3) { settle() }
                picture("review-jump")
                assertTrue(controls().any { node -> node.labels().any { it.startsWith("14. Repeated title") && it.contains("Required · Previously 1") } })
                press(KeyEvent.KEYCODE_BACK)
                select("Review order")
                assertFocused("Keep editing")
                assertTrue(controls().any { node -> node.labels().any { it.endsWith("Previously 2") } })
                press(KeyEvent.KEYCODE_BACK)
                select("Discard…")
                assertFocused("Keep editing")
                select("Discard changes")
                assertTrue(controls().any { "Edit upcoming" in it.labels() })
                assertTrue(transport.mutations.isEmpty())
                assertEquals(0, playRequests)
                return
            }
            if (visit == Visit.Find) {
                fun query(text: String) {
                    val field = controls().single { it.config.getOrNull(SemanticsActions.SetText) != null }
                    assertEquals(true, field.config.getOrNull(SemanticsProperties.Focused))
                    assertTrue(field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text)))
                    settle()
                }
                fun showing(label: String) = controls().any { node -> node.labels().any { label in it } }
                assertTrue(showing("Other show 0"))
                select("Find")
                query("good place")
                assertTrue(showing("1 match in All"))
                press(KeyEvent.KEYCODE_DPAD_DOWN)
                picture("guide-search")
                assertFocused("Show results")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertTrue(showing("The Good Place · Derek"))
                assertFalse(showing("Other show 0"))
                select("Find")
                query("Something else")
                assertTrue(showing("0 matches in All"))
                press(KeyEvent.KEYCODE_BACK)
                assertTrue(showing("The Good Place · Derek"))
                assertFalse(showing("Other show 0"))
                select("Clear search")
                assertTrue(showing("Other show 0"))
                assertEquals(0, playRequests)
                assertTrue(transport.mutations.isEmpty())
                return
            }
            if (visit == Visit.Following) {
                select("New channel")
                assertFocused("Personal channel")
                repeat(3) { press(KeyEvent.KEYCODE_DPAD_RIGHT) }
                picture("follow-choice")
                assertFocused("Follow a series")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                dispatcher.scheduler.advanceTimeBy(250)
                settle()
                picture("follow-picker")
                assertFocused("Back to guide")
                fun focused(label: String) = controls().any {
                    it.config.getOrNull(SemanticsProperties.Focused) == true && label in it.labels()
                }
                repeat(4) { if (!focused("Find a series")) press(KeyEvent.KEYCODE_DPAD_DOWN) }
                assertFocused("Find a series")
                assertNull(dialog())
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                picture("follow-search")
                assertNotNull(dialog())
                assertTrue(controls().any { "Search" in it.labels() })
                val query = controls().single { it.config.getOrNull(SemanticsActions.SetText) != null }
                assertTrue(query.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("Another show")))
                settle()
                press(KeyEvent.KEYCODE_BACK)
                assertNull(dialog())
                assertFocused("Find a series")
                assertFalse(controls().any { "Another show" in it.labels() })
                repeat(4) { if (!focused("Coast Road")) press(KeyEvent.KEYCODE_DPAD_DOWN) }
                picture("follow-result")
                assertFocused("Coast Road")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                picture("follow-existing")
                assertTrue(controls().any { "Open channel" in it.labels() })
                assertFocused("Cancel")
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
                assertFocused("Open channel")
                press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertEquals(CH_CHANNEL, feature.snapshot().board?.board?.channelId)
                assertTrue(transport.mutations.isEmpty())
                assertEquals(0, playRequests)
                return
            }
            picture("guide")
            select("New channel")
            picture("create")
            // The create panel must focus a safe choice as soon as it appears.
            assertFocused("Personal channel")
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            assertFocused("Build a lineup")
            picture("second-choice")
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            assertFocused("Personal channel")
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            val form = feature.snapshot().authoring!!.form
            assertTrue(form.draft is ChannelAuthoringDraft.Personal)
            picture("editor")
            // Opening the editor focuses Keep draft, without entering a text field.
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(form.key, feature.retainedForm()!!.key)
            select("Continue draft")
            assertEquals(form.key, feature.snapshot().authoring!!.form.key)
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            picture("editor-name")
            assertFocused("Channel name")
            assertNull(dialog())
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            val name = controls().single { it.config.getOrNull(SemanticsActions.SetText) != null }
            assertTrue(name.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("Quiet evenings")))
            settle()
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            picture("editor-apply")
            if (controls().none { it.config.getOrNull(SemanticsProperties.Focused) == true && "Apply" in it.labels() }) {
                press(KeyEvent.KEYCODE_DPAD_RIGHT)
            }
            assertFocused("Apply")
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertNull(dialog())
            assertEquals("Quiet evenings", feature.snapshot().authoring!!.form.draft.title())
            assertTrue(transport.mutations.isEmpty())
            select("Keep draft")
            select("Discard draft…")
            select("Discard draft")
            assertNull(feature.retainedForm())
            controller.open(CH_CHANNEL)
            settle()
            picture("programme")
            assertEquals(0, playRequests)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals("Focus returns to the primary playback action", 1, playRequests)
            select("Schedule")
            picture("schedule")
            select("Programme")
            select("Edit artwork")
            val original = requireNotNull(artwork.state.value.draft)
            assertEquals(ArtworkEntity("channel", CH_CHANNEL), original.entity)
            picture("artwork")
            assertFocused("Backdrop")
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            assertFocused("Thumbnail")
            picture("artwork-focus")
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            assertFocused("Backdrop")
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            select("Upload image")
            assertFocused("Choose from library")
            assertFalse(controls().any { "Upload image" in it.labels() })
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            val field = controls().single { it.config.getOrNull(SemanticsActions.SetText) != null }
            assertTrue(field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString("Coast")))
            settle()
            dispatcher.scheduler.advanceTimeBy(300)
            settle()
            picture("artwork-search")
            select("Coast Road")
            assertFocused("Choose from library")
            assertEquals("landscape", artwork.state.value.draft?.command?.backdrop?.source?.iid)
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertFocused("Artwork zoom")
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            val zoomed = requireNotNull(artwork.state.value.draft?.command?.backdrop)
            assertTrue("Right zooms the selected image", zoomed.crop.width < 10_000)
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertFocused("Artwork horizontal position")
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertFocused("Artwork vertical position")
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            val changed = requireNotNull(artwork.state.value.draft?.command?.backdrop)
            assertEquals(zoomed.crop.width, changed.crop.width)
            assertTrue(changed.crop.x < zoomed.crop.x)
            assertTrue(changed.crop.y > zoomed.crop.y)
            picture("artwork-crop")
            assertTrue(artTransport.saved.isEmpty())
            select("Cancel")
            picture("artwork-discard")
            assertFocused("Keep editing")
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            select("Save artwork")
            assertNull(artwork.state.value.draft)
            val (entity, sent) = artTransport.saved.single()
            assertEquals(original.entity, entity)
            assertEquals(original.command.copy(backdrop = changed), sent)
            assertNull(dialog())
            select("Edit sources & schedule")
            assertEquals(CH_CHANNEL, feature.snapshot().authoring!!.form.editingChannelId)
            assertTrue(transport.mutations.isEmpty())
        } finally {
            artwork.close()
            screen.recycle()
            views(root).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
            scope.cancel()
            activity.pause().stop().destroy()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
        }
    }
}

private class TvCoverTransport : ArtworkTransport {
    private var current = ArtworkPresentation(4, poster = ArtworkVariant("poster", "selected"),
        backdrop = ArtworkVariant("backdrop", "uploaded", ArtworkCrop(1000, 500, 7500, 7500)))
    val saved = mutableListOf<Pair<ArtworkEntity, ArtworkCommand>>()

    override suspend fun candidates(authority: CollectionAuthority, slot: ArtworkSlot, query: String): ApiResult<ArtworkCandidatePage> {
        assertEquals(ArtworkSlot.Backdrop, slot)
        assertEquals("Coast", query)
        return ApiResult.Success(ArtworkCandidatePage(listOf(ArtworkChoice("Coast Road",
            ImageRequestKey("landscape", BrowseImageCategory.Backdrop),
            SearchMediaId(SearchMediaType.Series, java.util.UUID.randomUUID().toString()), java.util.UUID.randomUUID().toString()))))
    }
    override suspend fun supported(authority: CollectionAuthority) = ApiResult.Success(true)
    override suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity) = ApiResult.Success(current)
    override suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand): ApiResult<ArtworkPresentation> {
        saved += entity to command
        current = current.copy(revision = current.revision + 1,
            backdrop = command.backdrop?.let { ArtworkVariant(requireNotNull(it.source.iid), "selected", it.crop) })
        return ApiResult.Success(current)
    }
    override suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String) = error("No upload")
    override suspend fun cancel(authority: CollectionAuthority, id: String) = error("No staged uploads")
}
