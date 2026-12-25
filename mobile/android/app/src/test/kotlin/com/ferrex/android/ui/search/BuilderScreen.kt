package com.ferrex.android.ui.search

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.AnnotatedString
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.connectivity.BuilderProgress
import com.ferrex.connectivity.BuilderStage
import java.io.File
import java.time.Duration
import kotlinx.coroutines.*
import kotlinx.coroutines.test.StandardTestDispatcher
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import org.junit.Assert.*
import org.robolectric.Robolectric
import org.robolectric.Shadows

/** Exercise the actual touch / remote actions after a retained journal changes
 * state. Progress and receipts must never suppress unrelated controls. */
internal class BuilderScreen(tv: Boolean = false, content: @Composable () -> Unit) : AutoCloseable {
    private val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val root get() = activity.get().window.decorView

    // Drive layout and drawing together with recomposition. Robolectric does
    // not deliver continuous vsync between remote or touch actions.
    private val clock = BroadcastFrameClock()
    private val dispatcher = StandardTestDispatcher()
    private val recomposer = Recomposer(dispatcher + clock)
    private val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
    private var frame = 0L
    private val metrics = root.resources.displayMetrics
    private val image = Bitmap.createBitmap(metrics.widthPixels, metrics.heightPixels, Bitmap.Config.ARGB_8888)
    private val canvas = Canvas(image)

    init {
        activity.get().setContent(parent = recomposer) {
            FerrexTheme(tv = tv) { Surface(Modifier.fillMaxSize(), color = ModernBrowseTheme.Canvas, content = content) }
        }
        activity.visible()
        root.dispatchWindowFocusChanged(true)
    }

    private fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
        (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()

    private fun settle() {
        repeat(8) {
            Snapshot.sendApplyNotifications()
            dispatcher.scheduler.runCurrent()
            clock.sendFrame(++frame * 32_000_000L)
            dispatcher.scheduler.runCurrent()
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(32))
            views(root).forEach { it.forceLayout() }
            root.measure(View.MeasureSpec.makeMeasureSpec(metrics.widthPixels, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(metrics.heightPixels, View.MeasureSpec.EXACTLY))
            root.layout(0, 0, metrics.widthPixels, metrics.heightPixels)
            root.draw(canvas)
        }
    }

    private fun nodes(): List<SemanticsNode> {
        settle()
        fun tree(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::tree)
        return views(root).mapNotNull { view ->
            view.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                ?.invoke(view) as? SemanticsOwner
        }.flatMap { tree(it.rootSemanticsNode) }
    }

    private fun SemanticsNode.matches(label: String) =
        config.getOrNull(SemanticsProperties.Text)?.any { it.text == label } == true ||
            config.getOrNull(SemanticsProperties.ContentDescription)?.any { it == label || it.startsWith("$label,") } == true ||
            config.getOrNull(SemanticsProperties.TestTag) == label

    fun displays(label: String) = nodes().any { it.matches(label) && it.boundsInRoot.height > 0 }

    fun tap(label: String) {
        val tree = nodes()
        val button = tree.firstOrNull { it.matches(label) && it.config.getOrNull(SemanticsActions.OnClick) != null }
            ?: error("No action for $label in ${tree.mapNotNull { it.config.getOrNull(SemanticsProperties.Text) }}")
        assertTrue(label, button.boundsInRoot.height > 0 && button.boundsInRoot.width > 0)
        assertFalse(label, SemanticsProperties.Disabled in button.config)
        assertTrue(label, button.config[SemanticsActions.OnClick].action!!.invoke())
        settle()
    }

    fun type(text: String) {
        val field = nodes().single { it.config.getOrNull(SemanticsActions.SetText) != null }
        assertFalse(SemanticsProperties.Disabled in field.config)
        assertTrue(field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text)))
        settle()
    }

    fun capture(scene: String) {
        settle()
        val folder = System.getenv("FERREX_BUILDER_CAPTURE_DIR")?.let(::File) ?: return
        File(folder, "$scene.png").outputStream().use { image.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    override fun close() {
        // Release the snapshot observers and frame callbacks before Robolectric
        // replaces this activity's main looper for the next screen.
        views(root).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
        recomposer.cancel()
        runner.cancel()
        dispatcher.scheduler.runCurrent()
        activity.pause().stop().destroy()
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
        image.recycle()
    }
}

internal fun builderScreenPresentation(actions: PhoneSearchActions): PhoneSearchPresentation {
    val server = "https://library.invalid"
    val account = "00000000-0000-4000-8000-000000000001"
    val query = "Quiet mysteries set by the sea"
    val command = DiscoveryPreparedCommand.discover(DiscoveryRequest(prompt = query, pipeline = DiscoveryPipelineOptions()))
    val record = DiscoveryReviewRecord(origin = server, authority = DiscoveryAuthority(account,
        "00000000-0000-4000-8000-000000000002", 3, 4), query = query, filters = SearchMediaFilters(), pending = command)
    val review = DiscoveryReviewState(phase = DiscoveryReviewPhase.Blocked, record = record,
        message = "Check the original request or set it aside.", canPause = true)
    return PhoneSearchPresentation(PhoneSearchState(identityKey = "builder", query = query, mode = PhoneSearchMode.Discovery,
        phase = PhoneSearchPhase.Ready, review = review), actions, LazyListState(),
        PhoneSearchArtwork("builder", ServerCacheScope.from(server, account), null) { null })
}

internal fun PhoneSearchPresentation.building(): PhoneSearchPresentation {
    val sample = BuilderProgress(7, "Building collection", "Total 18s elapsed", listOf(
        BuilderStage("Your idea", "Finished · 3s", null, true, false, true),
        BuilderStage("Library review", "Active · 15s", "Retries: 1", true, true, false),
        BuilderStage("Title selection", "Not reported", null, false, false, false),
    ), false)
    return copy(state = state.copy(canCancelDiscovery = true, review = state.review!!.copy(
        phase = DiscoveryReviewPhase.Running, busy = true, message = null, progress = sample)))
}

internal fun PhoneSearchPresentation.reviewing(name: String? = null): PhoneSearchPresentation {
    fun id(index: Int) = "00000000-0000-4000-8000-${index.toString().padStart(12, '0')}"
    val previous = state.review!!.record!!
    val authority = previous.authority
    val request = DiscoveryRequest(id(4), state.query, DiscoveryPipelineOptions())
    val rule = DiscoveryRule(1, request.filters, request.pipeline, request.prompt, emptyList(), request.filters, emptyList(), 8, false)
    val titles = listOf("The Harbour at Dusk", "Tides of Winter")
    val picks = titles.mapIndexed { index, title ->
        val media = SearchMediaId(if (index == 0) SearchMediaType.Movie else SearchMediaType.Series, id(index + 8))
        DiscoveryChoice(media, title, GlobalSearchCard(media.id, media, id(3), title, year = 2017 + index),
            emptyList(), "An isolated coastal community and an investigator with a secret.")
    }
    val proposal = DiscoveryProposal(picks, DiscoveryCoverage(32, 12, true), selectionContractVersion = 2L, id = id(6),
        runId = id(7), ownerId = id(1), serverId = id(2), policyRevision = 3, corpusRevision = 4,
        request = request)
    val operation = DiscoveryOperation(request.requestId, authority, DiscoveryRunRecord("succeeded", proposal,
        proposalId = proposal.id, runId = proposal.runId), "review-v1", rule)
    val record = previous.copy(pending = null, current = operation, saveTitle = name)
    val review = DiscoveryReviewState(DiscoveryReviewPhase.Ready, record)
    val results = proposal.searchOutcome(request.prompt)
    return copy(state = state.copy(review = review, outcome = results,
        rows = results.rows.mapIndexed { index, row ->
            PhoneSearchRow("pick-$index", row, (row as? SearchResultRow.Resolved)?.let(results::interpretationFor))
        }),
        proposalSave = PhoneDiscoveryCollectionSaveState(canSubmit = name != null))
}

/** Episode rows belong to a single series result, even on the TV tab. */
internal fun PhoneSearchPresentation.episodeMatches(): PhoneSearchPresentation {
    val series = SearchMediaId(SearchMediaType.Series, "00000000-0000-4000-8000-000000000008")
    val episode = SearchMediaId(SearchMediaType.Episode, "00000000-0000-4000-8000-000000000009")
    val library = "00000000-0000-4000-8000-000000000003"
    val parent = SearchResultRow.Resolved(series, "Seaside Stories", "2017 • 1 matching episode", library,
        null, null, SearchDetailTarget(series.type, series.id, library), groupId = series.id,
        searchSection = SearchResultSection.Titles, highlightTitle = true)
    val child = parent.copy(sourceId = episode, title = "Lost at Sea", subtitle = "Season 1 • Episode 3",
        isEpisodeMatch = true, seriesTitle = parent.title, target = SearchDetailTarget(episode.type, episode.id, library))
    val results = MediaSearchOutcome.Results("sea", listOf(parent, child), false, totalGroups = 1)
    return copy(state = state.copy(query = results.query, mode = PhoneSearchMode.Search, phase = PhoneSearchPhase.Ready,
        resultTab = PhoneSearchResultTab.Series, outcome = results, review = null,
        rows = results.rows.map { PhoneSearchRow(it.sourceId.id, it, null) }))
}
