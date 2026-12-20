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
    private val controller = ChannelController(transport, MemoryChannelStore(), scope, { it == binding }, object : ChannelEffects {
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
    }, { _, _, _ -> null }, scope)
    private var visible = true
    private var playRequests = 0
    private val bindings = TvChannelFeatureBindings(feature,
        playLocal = { playRequests++; true },
        nextTurn = { error("Unrequested skip") },
        details = { error("Unrequested detail") })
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
    fun openCreateKeepAndResumeFromTheTelevisionGuide() = renderVisit(review = false)

    @Test(timeout = 60_000)
    fun aLongOrderCanBeReviewedThroughTheLastRemovalWithoutFocusingApply() = renderVisit(review = true)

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
            renderVisit(review = false, library = LibraryRepositoryState(cache, listOf(LibraryInfo(CH_CHANNEL, "Shows", LibraryKind.Series))))
        } finally {
            ContentAccessAuthority.lapse()
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    private fun renderVisit(review: Boolean, library: LibraryRepositoryState? = null) {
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
            controller.bind(binding)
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
                                if (review) {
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
            if (review) {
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
            if (library != null) {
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
