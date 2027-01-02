package com.ferrex.android.tv.ui

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.core.detail.storyCatchUp

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.onPreviewKeyEvent
import com.ferrex.android.ui.connections.DetailRead
import com.ferrex.android.ui.connections.ConnectionArtwork
import com.ferrex.android.ui.connections.DetailCreditGrid
import com.ferrex.android.ui.connections.rememberDetailCredits
import com.ferrex.android.tv.ui.detail.TvCreditRow
import com.ferrex.android.tv.ui.detail.tvOffset
import com.ferrex.android.tv.ui.detail.tvSlots
import com.ferrex.android.tv.ui.detail.tvStart
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailArtRole
import com.ferrex.android.core.detail.DetailFactItem
import com.ferrex.android.core.detail.DetailFreshnessKind
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.DetailMetadataKind
import com.ferrex.android.core.detail.DetailPageAction
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.detail.DetailPageArt
import com.ferrex.android.core.detail.DetailPageKind
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailPageSession
import com.ferrex.android.core.detail.DetailRailKind
import com.ferrex.android.core.detail.DetailWatchBar
import com.ferrex.android.core.detail.DetailWatchStateKind
import com.ferrex.android.core.detail.WatchBarExtra
import com.ferrex.android.core.detail.WatchBarItem
import com.ferrex.android.core.detail.WatchBarTarget
import com.ferrex.android.core.detail.barScope
import com.ferrex.android.core.detail.browseIcon
import com.ferrex.android.core.detail.detailWatchBar
import com.ferrex.android.core.detail.section
import com.ferrex.android.core.detail.withBulkWatchAvailability
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.tv.ui.detail.TvAbout
import com.ferrex.android.tv.ui.detail.TvCouchPage
import com.ferrex.android.tv.ui.detail.TvDetailArt
import com.ferrex.android.tv.ui.detail.TvDetailArtwork
import com.ferrex.android.tv.ui.detail.TvDetailNotice
import com.ferrex.android.tv.ui.detail.TvDetailRow
import com.ferrex.android.tv.ui.detail.TvEpisodeRail
import com.ferrex.android.tv.ui.detail.TvNoticeRow
import com.ferrex.android.tv.ui.detail.TvOption
import com.ferrex.android.tv.ui.detail.TvOptionsPanel
import com.ferrex.android.tv.ui.detail.TvPeopleRail
import com.ferrex.android.tv.ui.detail.TvSeasonTabs
import com.ferrex.android.tv.ui.detail.TvWatchBar
import com.ferrex.android.tv.ui.detail.couchDirection
import com.ferrex.android.tv.ui.detail.couchRow
import com.ferrex.android.tv.ui.detail.rememberTvBarWidth
import com.ferrex.android.tv.ui.detail.section
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.detail.PhoneDetailFollow
import com.ferrex.android.ui.detail.PhoneDetailRecovery
import com.ferrex.android.ui.detail.color
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.presentation.core.BarControl
import com.ferrex.presentation.core.BarRoom
import com.ferrex.presentation.core.BarScope
import com.ferrex.presentation.core.CouchEffect
import com.ferrex.presentation.core.CouchFocus
import com.ferrex.presentation.core.CouchRow
import com.ferrex.presentation.core.CouchRowFact
import com.ferrex.presentation.core.DetailEffect
import com.ferrex.presentation.core.SectionKind
import com.ferrex.presentation.ffi.couchTimeLeft
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first

/**
 * A movie's, series', season's or episode's page on the TV. It opens on its title with Play focused:
 * the watch bar, then a series' seasons and episodes, then everything else. Which row follows which,
 * and where the remote goes, is the shared ten-foot controller's ([TvCouchPage]), as on the desktop.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TvMediaDetailScreen(
    detailResult: DetailLoadResult?,
    watchState: WatchRepositoryState,
    libraryFreshness: LibraryFreshness,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    playbackNotice: String?,
    connectionStatus: AuthenticatedConnectionUi,
    onBack: () -> Unit,
    onRetryConnection: () -> Unit,
    onRetryCacheSync: () -> Unit,
    onClearSelectedCache: () -> Unit,
    onClearAllCache: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryWatch: () -> Unit,
    onClearProgress: (String) -> Unit,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
    onBulkWatch: ((com.ferrex.android.core.watch.BulkWatchScope, Boolean) -> Unit)? = null,
    bulkWatchAvailable: Boolean = false,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDetail: (MediaRouteArgs) -> Unit,
    onOpenDiagnostics: () -> Unit,
    onSave: (() -> Unit)? = null,
    onConnections: (() -> Unit)? = null,
    follow: PhoneDetailFollow? = null,
    /** Left from the first control of a row. */
    onLeaveToSidebar: () -> Unit = {},
    onCatchUp: ((PlaybackRouteContract) -> Unit)? = null,
    retainedCouch: TvCouchPage? = null,
    retainedScrollState: ScrollState? = null,
    retainedRailStates: MutableMap<String, LazyListState>? = null,
    restoreFocus: Boolean = true,
    manualWatch: com.ferrex.android.core.watch.GlobalWatchPresentation? = null,
    onManualWatch: ((() -> kotlinx.coroutines.Deferred<com.ferrex.android.core.watch.ManualWatchOutcome>) -> Unit)? = null,
    placeHost: com.ferrex.android.ui.detail.StoryPlaceHost? = null,
    watchLoading: Boolean = false,
    playsFrom: PlaysFrom? = null,
) {
    val networkEnabled = connectionStatus.networkActionsEnabled
    val ordinaryPage = remember(detailResult, watchState, libraryFreshness, imageResolutions, networkEnabled,
        connectionStatus.networkActionMessage, bulkWatchAvailable) {
        detailResult?.let { result ->
            DetailPageMapper.toPage(result = result, watchState = watchState, libraryFreshness = libraryFreshness,
                imageResolutions = imageResolutions, networkActionsEnabled = networkEnabled,
                networkActionMessage = connectionStatus.networkActionMessage).withBulkWatchAvailability(bulkWatchAvailable)
        }
    }
    // D11: a movie's or episode's global watch record supplies the toggle, Undo last and Retry
    // watch action, from Rust with their Availability and copy, as on the phone. Keyed on what the
    // projection reads, so an image emission crosses no bridge.
    val manual = remember(ordinaryPage?.route, ordinaryPage?.kind, manualWatch, networkEnabled,
        connectionStatus.networkActionMessage, onManualWatch != null) {
        ordinaryPage?.takeIf { manualWatch != null }?.let { com.ferrex.android.ui.detail.phoneDetailManualWatch(it, manualWatch,
            networkEnabled, onManualWatch != null, connectionStatus.networkActionMessage) }
    }
    val page = remember(ordinaryPage, manual) { ordinaryPage?.withManualWatch(manual) }
    val localCouch = remember { TvCouchPage() }
    val couch = retainedCouch ?: localCouch
    // Retained data belongs above the route; focus and layout nodes belong to this visit.
    key(couch) {
        BoxWithConstraints(Modifier.fillMaxSize()) {
            val width = maxWidth - PageInset * 2
            val art = page?.takeIf { it.emptyState == null }?.let { tvHeroArt(it, width) }
            // This visit's DetailPage controllers (I2): the page's, the global watch record's, and the shown
            // season's. Each is shown the facts behind the actions it renders, so a tap carries that view's revision.
            val pageSession = remember { DetailPageSession() }
            val watchSession = remember { DetailPageSession() }
            val pageRevision = page?.detailFacts?.let(pageSession::show)
            val watchRevision = manual?.facts?.let(watchSession::show)
            val selector = page?.seasonSelector
            val seasonSession = remember(selector?.selectedSeasonId) { DetailPageSession() }
            val seasonRevision = selector?.playbackFacts?.let(seasonSession::show)
            val seasonWatchSession = remember(selector?.selectedSeasonId) { DetailPageSession() }
            val seasonWatchRevision = selector?.watchFacts?.let(seasonWatchSession::show)
            // A tap steps Activate on the controller whose view showed it; only an effect Rust returns for
            // that view's revision is carried out (a stale tap is dropped).
            fun activate(action: DetailPageAction) {
                val ofSeason = selector?.actions?.contains(action) == true
                val (session, revision) = when {
                    manual?.actions?.any { it.first == action } == true -> watchSession to watchRevision
                    ofSeason && action.bulkScope != null -> seasonWatchSession to seasonWatchRevision
                    ofSeason && action.effect is DetailEffect.Play -> seasonSession to seasonRevision
                    else -> pageSession to pageRevision
                }
                if (revision != null && session.activate(revision, action)) action.dispatchDetailAction(
                    page = page ?: return, manualWatch = manual, onManualWatch = onManualWatch, onBack = onBack,
                    onRetryCacheSync = onRetryCacheSync, onClearSelectedCache = onClearSelectedCache, onClearAllCache = onClearAllCache,
                    onChangeServer = onChangeServer, onResetConnection = onResetConnection, onRetryWatch = onRetryWatch,
                    onClearProgress = onClearProgress, onMarkMovieWatched = onMarkMovieWatched, onMarkEpisodeWatched = onMarkEpisodeWatched,
                    onMarkSeriesWatched = onMarkSeriesWatched, onBulkWatch = onBulkWatch, onPlaybackContract = onPlaybackContract,
                    onOpenDiagnostics = onOpenDiagnostics)
            }
            fun choose(item: WatchBarItem) = when (val target = item.target) {
                is WatchBarTarget.Action -> activate(target.action)
                is WatchBarTarget.Extra -> target.extra.onSelect()
            }

            val save by rememberUpdatedState(onSave)
            val open by rememberUpdatedState(onOpenDetail)
            val followNow by rememberUpdatedState(follow)
            val barWidth = rememberTvBarWidth(art?.let { width - it.width - HeroGap } ?: width)
            val bar = remember(page?.actions, page?.kind, page?.parentLinks, onSave != null, follow?.label, follow?.enabled, networkEnabled, barWidth) {
                if (page == null || page.emptyState != null) DetailWatchBar.Empty else detailWatchBar(
                    page.actions.filterNot { it.kind == DetailPageActionKind.Back },
                    buildList {
                        if (onSave != null) add(WatchBarExtra.save(networkEnabled, "Reconnect before saving to a collection.".takeUnless { networkEnabled }) { save?.invoke() })
                        follow?.let { add(WatchBarExtra(BarControl.Follow, it.label, it.enabled) { followNow?.onClick?.invoke() }) }
                        // Both parent links open the series at this season, so the season's says it all.
                        page.parentLinks.lastOrNull()?.let { link -> add(WatchBarExtra(BarControl.OpenSeason, link.label) { open(link.route) }) }
                    }, page.kind.barScope, BarRoom.WIDE, barWidth)
            }
            val seasonBar = remember(selector?.actions) {
                selector?.let { detailWatchBar(it.actions, emptyList(), BarScope.EPISODES, BarRoom.WIDE) } ?: DetailWatchBar.Empty
            }
            val findPlace = com.ferrex.android.ui.detail.findMyPlace(placeHost, detailResult, page, pageSession, pageRevision, tv = true)
            playbackNotice?.let { FerrexFeedback("Playback", it) }
            tvDetailNotices(page, bar, connectionStatus, follow?.recovery, watchLoading, ::activate, onRetryConnection)
                .forEach { notice -> key(notice.key) {
                    val kind = when {
                        notice.key == "follow" || notice.key == "watch-write" -> FeedbackKind.Alert
                        notice.key.startsWith("watch:") -> FeedbackKind.Issue
                        else -> FeedbackKind.WarningToast
                    }
                    FerrexFeedback(notice.title, notice.message.orEmpty(), kind, subject = page?.stableKey,
                        testTag = "tv-detail-notice:" + notice.key,
                        action = notice.action?.let { FerrexStatusAction(it, enabled = notice.enabled,
                            rereads = notice.key == "missing", onClick = notice.onAction) })
                } }
            val storyTools = buildList {
                if (findPlace != null) {
                    add(TvDetailNotice("place", "Lost your place?", "Browse silent stills without moving your saved place.",
                        "Find my place", true) { findPlace() })
                }
                val recap = page?.storyCatchUp(detailResult)
                if (recap != null && onCatchUp != null && pageRevision != null) {
                    add(TvDetailNotice("story", "Story", recap.disabledReason ?: "Revisit earlier scenes before you continue.",
                        "Catch me up", recap.enabled) {
                        if (pageSession.activate(pageRevision, recap)) recap.playbackContract?.let(onCatchUp)
                    })
                }
            }
            val rails = remember(page?.rails, selector) { page?.rails.orEmpty().filter { it.items.isNotEmpty() && it.kind in TvRails } }
            val discovery = rememberDetailCredits(page)
            val credits = discovery?.takeIf { it.visible }
            if (credits != null) DetailCreditGrid(credits, ConnectionArtwork(imageResolutions, imageLoader), tv = true)
            val suggestions = section(SectionKind.RECOMMENDATIONS)
            val opening = rails.takeWhile {
                it.kind == DetailRailKind.Episodes || it.kind == DetailRailKind.SiblingEpisodes
            }.size
            val beforeCredits = credits?.insertAfter(rails, opening) ?: opening
            val facts = remember(page, detailResult) { page?.let { it.aboutFacts(detailResult) }.orEmpty() }
            val seasonIndex = selector?.entries?.indexOfFirst { it.stableId == selector.selectedSeasonId } ?: -1
            val rows = buildList {
                add(CouchRowFact.Bar(bar.row))
                if (storyTools.isNotEmpty()) add(CouchRowFact.Notices(storyTools.size.toUInt()))
                selector?.let { add(CouchRowFact.Section(SectionKind.SEASONS, it.entries.size.toUInt(), seasonIndex.takeIf { at -> at >= 0 }?.toUInt(), null)) }
                for (index in 0..rails.size) {
                    if (index == beforeCredits && credits != null) {
                        add(CouchRowFact.Section(SectionKind.RECOMMENDATIONS, credits.tvSlots().toUInt(),
                            credits.tvStart().toUInt(), null))
                    }
                    val rail = rails.getOrNull(index) ?: continue
                    add(CouchRowFact.Section(rail.kind.section, rail.items.size.toUInt(),
                        credits?.portrait?.takeIf { it.rail == rail.stableKey }?.index?.toUInt()
                            ?: rail.items.indexOfFirst { it.selected }.takeIf { it >= 0 }?.toUInt(),
                        selector?.selectedSeasonId?.takeIf { rail.kind == DetailRailKind.Episodes }?.let(DetailPageMapper::presentationKey)))
                }
                if (page != null && page.emptyState == null && (!page.overview.isNullOrBlank() || facts.isNotEmpty())) add(CouchRowFact.About(1u))
            }
            SideEffect { couch.show(rows) }

            var options by remember { mutableStateOf<TvDetailOptions?>(null) }
            var season by remember { mutableStateOf<Int?>(null) }
            LaunchedEffect(season) {
                // Held Right crosses many tabs; the page shows the one the remote rests on.
                val index = season ?: return@LaunchedEffect
                delay(TvSeasonSettleMillis)
                season = null
                selector?.entries?.getOrNull(index)?.takeIf { it.stableId != selector.selectedSeasonId }?.route?.let(onOpenDetail)
            }
            fun carryOut(effects: List<CouchEffect>) = effects.forEach { effect ->
                when (effect) {
                    is CouchEffect.SelectSeason -> season = effect.index.toInt()
                    CouchEffect.LeaveToSidebar -> { couch.holdsRemote = false; onLeaveToSidebar() }
                }
            }
            val focusAllowed = LocalTvFocusAllowed.current && restoreFocus
            // Only focus an item from the rows we just composed. A cached reply
            // can finish before the loading row's effects even start. Its slot
            // zero then becomes About and the first film moves to slot one.
            val target = credits?.takeIf { focusAllowed && !it.retiring && it.reveal && it.read != DetailRead.Loading }
                ?.let { CouchFocus(suggestions, it.tvStart().toUInt()) }
            val ticket = credits?.request
            LaunchedEffect(credits, ticket, target) {
                if (credits == null || target == null) return@LaunchedEffect
                // OK can still reverse a moving drawer from the portrait.
                // Allow the rail to attach. Once the cover is visible, use
                // the last bit of travel under its caption to move focus.
                // A deliberate move cancels this effect and keeps that focus.
                withFrameNanos { }
                snapshotFlow { credits.drawer.progress }.first { it >= .92f }
                if (!credits.current() || !credits.reveal || credits.request != ticket) return@LaunchedEffect
                if (couch.holdsRemote) couch.focused(target)
                credits.revealed()
            }
            val scroll = retainedScrollState ?: rememberScrollState()
            val margin = with(LocalDensity.current) { 28.dp.roundToPx() }
            LaunchedEffect(couch.view, couch.placement, focusAllowed) {
                if (!focusAllowed || !couch.holdsRemote) return@LaunchedEffect
                couch.scrollTarget(scroll.viewportSize, margin)?.let { if (it != scroll.value) scroll.animateScrollTo(it) }
            }
            val suggestionFocus = couch.view.focus?.takeIf { it.row == suggestions }
            val filmIndex = suggestionFocus?.index?.toInt()?.minus(credits?.tvOffset() ?: 0)
            val posterFocus = filmIndex != null && filmIndex in credits?.matches?.films.orEmpty().indices
            LaunchedEffect(couch.view.focus, focusAllowed, couch.holdsRemote, options == null,
                credits?.read.takeIf { suggestionFocus != null }) {
                val focus = couch.view.focus ?: return@LaunchedEffect
                if (!focusAllowed || !couch.holdsRemote || options != null) return@LaunchedEffect
                // A rail may still be composing the item it scrolled to.
                repeat(TvFocusAttempts) {
                    if (runCatching { couch.requester(focus).requestFocus(); true }.getOrDefault(false)) return@LaunchedEffect
                    withFrameNanos { }
                }
            }

            CompositionLocalProvider(LocalTvFocusAllowed provides focusAllowed, LocalBringIntoViewSpec provides TvRowOwnedScroll) {
                ModernBrowseTypography {
                    Box(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas).testTag(FerrexQaTags.Tv.Detail)
                        .onFocusChanged { if (it.hasFocus) couch.holdsRemote = true }
                        .onKeyEvent { event ->
                            // The focused poster can consume directions on its back. All other
                            // directions still go to the shared controller, once per key down.
                            val direction = event.key.couchDirection
                            if (posterFocus && direction != null && event.type == KeyEventType.KeyDown) {
                                carryOut(couch.move(direction))
                                true
                            } else false
                        }
                        .onPreviewKeyEvent { event ->
                            val direction = event.key.couchDirection
                            // A move made after choosing a person outranks the pending focus transfer.
                            if (direction != null && event.type == KeyEventType.KeyDown && discovery?.reveal == true) {
                                discovery.moved()
                            }
                            when {
                                posterFocus && (direction != null ||
                                    event.nativeKeyEvent.keyCode == android.view.KeyEvent.KEYCODE_MENU) -> false
                                event.nativeKeyEvent.keyCode == android.view.KeyEvent.KEYCODE_MENU &&
                                    onConnections != null && focusAllowed && options == null -> {
                                    if (event.type == KeyEventType.KeyUp && !event.nativeKeyEvent.isCanceled) onConnections()
                                    true
                                }
                                event.type != KeyEventType.KeyDown -> false
                                direction != null -> { carryOut(couch.move(direction)); true }
                                // The remote's Play key starts the episode it is on, or what Play does here.
                                event.key == Key.MediaPlay || event.key == Key.MediaPlayPause -> {
                                    val row = (couch.view.focus?.row as? CouchRow.Section)?.kind
                                    val episode = rails.firstOrNull { it.kind.section == row }?.items?.getOrNull(couch.view.focus?.index?.toInt() ?: -1)
                                    episode?.playbackContract?.let(onPlaybackContract)
                                        ?: bar.primary?.takeIf { it.enabled }?.let(::choose)
                                    true
                                }
                                else -> false
                            }
                        }) {
                        val artwork = remember(imageResolutions, imageLoader, scope) { TvDetailArtwork(imageResolutions, imageLoader, scope) }
                        if (page != null && page.emptyState == null) TvDetailBackdrop(page, artwork, scroll)
                        val play = if (bar.row.isEmpty()) null else couch.requester(CouchFocus(CouchRow.Bar, 0u))
                        Column(Modifier.fillMaxSize()
                            .then(if (options == null) Modifier.tvPageTop(scroll, play) else Modifier)
                            .verticalScroll(scroll).onPlaced { couch.content = it }.padding(start = PageInset, top = 20.dp, bottom = 24.dp),
                            verticalArrangement = Arrangement.spacedBy(18.dp)) {
                            when {
                                page == null -> TvCompactText("Loading details…", TvCompactTextRole.Heading)
                                page.emptyState != null -> TvCompactText(page.emptyState.title, TvCompactTextRole.Heading)
                                else -> TvDetailHero(page, detailResult, playsFrom, art, bar, couch, watchState, artwork, onConnections, ::choose) {
                                    options = TvDetailOptions(page.title, null, bar.more, titleActions = true)
                                }
                            }
                            if (storyTools.isNotEmpty()) TvDetailRow(CouchRow.Notices, couch, Modifier.padding(end = PageInset)) {
                                storyTools.forEachIndexed { index, notice ->
                                    key(notice.key) { TvNoticeRow(notice, CouchFocus(CouchRow.Notices, index.toUInt()), couch) }
                                }
                            }
                            val railStates = retainedRailStates ?: remember { mutableMapOf() }
                            if (selector != null) TvDetailRow(section(SectionKind.SEASONS), couch) {
                                TvSeasonTabs(selector.entries, seasonIndex, couch, railStates.getOrPut("seasons") { LazyListState() }) {
                                    val shown = selector.entries.getOrNull(seasonIndex)
                                    options = TvDetailOptions(shown?.title ?: "Season", shown?.badge, seasonBar.list)
                                }
                            }
                            for (index in 0..rails.size) {
                                if (index == beforeCredits && credits != null) {
                                    val state = railStates.getOrPut("credit-films") { LazyListState() }
                                    val portraits = credits.portrait?.let { railStates.getOrPut(it.rail) { LazyListState() } }
                                    key(credits.portrait?.rail) {
                                        TvCreditRow(credits, couch, state, artwork, portraits)
                                    }
                                }
                                val rail = rails.getOrNull(index) ?: continue
                                val row = section(rail.kind.section)
                                val state = railStates.getOrPut(rail.stableKey) { LazyListState() }
                                // The season tabs already name the episodes under them.
                                val title = rail.title.takeUnless { rail.kind == DetailRailKind.Episodes && selector != null }
                                key(rail.kind) {
                                    TvDetailRow(row, couch, title = title) {
                                        if (rail.kind == DetailRailKind.Episodes || rail.kind == DetailRailKind.SiblingEpisodes)
                                            TvEpisodeRail(row, rail.items, couch, state, artwork) { it.route?.let(onOpenDetail) }
                                        else TvPeopleRail(row, rail.items, couch, state, artwork, discovery, rail.stableKey)
                                    }
                                }
                            }
                            if (rows.any { it is CouchRowFact.About }) TvDetailRow(CouchRow.About, couch, Modifier.padding(end = PageInset), title = "About") {
                                TvAbout(page?.overview, facts, couch)
                            }
                        }
                    }
                    options?.let { shown ->
                        val choices = shown.items.map { item ->
                            TvOption(item.place.name.lowercase() + ":" + item.name, item.icon.browseIcon, item.name,
                                item.enabled, item.reason) { choose(item) }
                        }
                        // Some remotes have no Menu key. Keep the page's existing
                        // actions in order, and leave the season controls alone.
                        val explore = if (shown.titleActions && onConnections != null) {
                            listOf(TvOption("connections", "connections", "Connections", true, null, onConnections))
                        } else emptyList()
                        TvOptionsPanel(shown.title, shown.detail, choices + explore) { options = null }
                    }
                }
            }
        }
    }
}

/** An open `⋯` or season panel. */
private class TvDetailOptions(
    val title: String, val detail: String?, val items: List<WatchBarItem>, val titleActions: Boolean = false,
)

private const val TvSeasonSettleMillis = 120L
private const val TvFocusAttempts = 6
private val EpisodeCoordinate = Regex("(Season|Episode) \\d+")

/** Related titles arrive as names alone and open nothing, so About lists them instead of a rail. */
private val TvRails = setOf(DetailRailKind.Episodes, DetailRailKind.SiblingEpisodes, DetailRailKind.Cast, DetailRailKind.GuestCast, DetailRailKind.Crew)

private val PageInset = 24.dp
private val HeroGap = 24.dp

/** The artwork beside the title: a poster, or an episode's still at the size of its cards below. */
private class TvHeroArt(val art: DetailPageArt, val width: Dp, val aspect: Float)

/** None where the title and its controls need the width more. */
private fun tvHeroArt(page: DetailPageModel, width: Dp): TvHeroArt? {
    val art = page.hero.foreground ?: page.hero.background
    val still = art.role == DetailArtRole.Still || art.role == DetailArtRole.Backdrop
    return TvHeroArt(art, if (still) 208.dp else 136.dp, if (still) 16f / 9f else 2f / 3f).takeIf { width - it.width - HeroGap >= 280.dp }
}

/** Title, facts, the first lines of the synopsis and the watch bar: everything needed to press Play. */
@Composable
private fun TvDetailHero(page: DetailPageModel, result: DetailLoadResult?, playsFrom: PlaysFrom?, art: TvHeroArt?, bar: DetailWatchBar,
    couch: TvCouchPage, watchState: WatchRepositoryState, artwork: TvDetailArtwork, onConnections: (() -> Unit)?,
    onSelect: (WatchBarItem) -> Unit, onMore: () -> Unit) {
    val playing = (bar.primary?.target as? WatchBarTarget.Action)?.action
    val saved = playing?.takeIf { it.kind == DetailPageActionKind.Resume }?.playbackContract?.logicalMediaId?.let(watchState::mediaProgress)
    val progress = saved?.progressRatio?.takeIf { it > 0f }
    Row(Modifier.fillMaxWidth().padding(end = PageInset), horizontalArrangement = Arrangement.spacedBy(HeroGap)) {
        art?.let {
            // Pointer and accessibility activation do not add a second D-pad
            // target before Play. The existing watch bar owns remote focus.
            val current by rememberUpdatedState(onConnections)
            val target = if (onConnections == null) Modifier else Modifier
                .pointerInput(page.stableKey) { detectTapGestures { current?.invoke() } }
                .semantics(mergeDescendants = true) {
                    onClick("Connections for ${page.title}") { onConnections(); true }
                }
            TvDetailArt(it.art, it.aspect, artwork, Modifier.width(it.width).aspectRatio(it.aspect).then(target)) {
                BrowseIcon("play", size = 28.dp, tint = ModernBrowseTheme.Muted)
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            // An episode names its series first; a movie's or series' tagline waits in About.
            page.subtitle?.takeIf { it.isNotBlank() && page.kind in setOf(DetailPageKind.Episode, DetailPageKind.Season) }
                ?.let { TvCompactText(it, TvCompactTextRole.Control, maxLines = 1, color = ModernBrowseTheme.Teal) }
            Text(page.title, Modifier.semantics { heading() }, color = ModernBrowseTheme.Text, fontSize = 27.sp, lineHeight = 32.sp,
                fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
            // An episode's season and number are in the line above its title.
            TvFacts(page.metadata.filter { (it.kind == DetailMetadataKind.Descriptive || it.kind == DetailMetadataKind.AudienceRating) &&
                !(page.kind == DetailPageKind.Episode && EpisodeCoordinate.matches(it.label)) }.map { it.label } +
                result.genres().take(2), playsFrom)
            page.overview?.takeIf { it.isNotBlank() }?.let {
                Text(it, Modifier.widthIn(max = 474.dp), color = ModernBrowseTheme.Text, fontSize = 13.sp, lineHeight = 19.sp,
                    maxLines = 3, overflow = TextOverflow.Ellipsis)
            }
            Spacer(Modifier.height(4.dp))
            TvWatchBar(bar, couch, progress, onSelect, onMore, Modifier.couchRow(CouchRow.Bar, couch))
            val focused = couch.view.focus?.takeIf { it.row == CouchRow.Bar && couch.holdsRemote }?.let { bar.row.getOrNull(it.index.toInt()) }?.let(bar::item)
            val next = (result as? DetailLoadResult.Series)?.detail?.episodes?.firstOrNull { it.id == playing?.playbackContract?.logicalMediaId }?.title
            val left = saved?.let { couchTimeLeft((it.positionSeconds * 1000).toULong(), (it.durationSeconds * 1000).toULong()) }?.en
            val watch = page.watchState?.let { state -> when {
                page.kind == DetailPageKind.Movie || page.kind == DetailPageKind.Episode -> "Watched".takeIf { state.state == DetailWatchStateKind.Watched }
                state.state == DetailWatchStateKind.Unknown || state.state == DetailWatchStateKind.Unavailable -> null
                else -> state.message.removeSuffix(".")
            } }
            // One line under the bar: why the focused control is off, what just happened, or where playback stands.
            TvCompactText(focused?.takeIf { !it.enabled }?.reason ?: page.statusNote ?: listOfNotNull(next, left, watch).joinToString("  ·  "),
                TvCompactTextRole.Metadata, Modifier.semantics { liveRegion = LiveRegionMode.Polite }, maxLines = 2, minLines = 1)
        }
    }
}

private const val Between = "  ·  "

/** The line under the title. Which source plays it stands last, and where there is too little room the facts before it make way, the last ones first. */
@Composable
private fun TvFacts(facts: List<String>, from: PlaysFrom?) {
    val words = from?.words
    if (words == null) {
        if (facts.isNotEmpty()) TvCompactText(facts.joinToString(Between), TvCompactTextRole.Control, maxLines = 1)
        return
    }
    Layout(content = {
        facts.forEach { TvCompactText(it + Between, TvCompactTextRole.Control, maxLines = 1) }
        Row(verticalAlignment = Alignment.CenterVertically) {
            val color = from.color(otherwise = ModernBrowseTheme.Text)
            if (from.isAway) BrowseIcon("warning", Modifier.padding(end = 5.dp), size = 12.dp, tint = color)
            TvCompactText(words, TvCompactTextRole.Control, maxLines = 2, color = color)
        }
    }) { parts, room ->
        val source = parts.last().measure(room.copy(minWidth = 0, minHeight = 0))
        var left = room.maxWidth - source.width
        val line = parts.dropLast(1).map { it.measure(Constraints()) }.takeWhile { left -= it.width; left >= 0 } + source
        val height = line.maxOf { it.height }
        layout(line.sumOf { it.width }, height) {
            var x = 0
            line.forEach { it.placeRelative(x, (height - it.height) / 2); x += it.width }
        }
    }
}

/** Keep one backdrop crop through the credits. Opening a drawer must not
 * reframe the scene or kick off a second image request. */
@Composable
private fun TvDetailBackdrop(page: DetailPageModel, artwork: TvDetailArtwork, scroll: ScrollState) {
    val art = page.hero.background
    if (art.mediaArt == null || artwork.loader == null) return
    BoxWithConstraints(Modifier.fillMaxSize().semantics { contentDescription = "" }) {
        val people = page.rails.any {
            it.items.isNotEmpty() && (it.kind == DetailRailKind.Cast ||
                it.kind == DetailRailKind.Crew || it.kind == DetailRailKind.GuestCast)
        }
        val width = maxWidth * .62f
        val height = if (people) maxHeight else width * 9f / 16f
        val canvas = ModernBrowseTheme.Canvas
        val shade = if (people) Brush.verticalGradient(
            .2f to Color.Transparent, .49f to canvas.copy(alpha = .72f),
            .78f to canvas.copy(alpha = .78f), 1f to canvas,
        ) else Brush.verticalGradient(.35f to Color.Transparent, 1f to canvas)
        Box(Modifier.align(Alignment.TopEnd).width(width).height(height).graphicsLayer {
            val progress = (scroll.value / (size.width * 9f / 16f)).coerceIn(0f, 1f)
            translationY = if (people) -progress * size.height * .12f else -scroll.value * .5f
            alpha = .75f - progress * (if (people) .60f else .75f)
        }) {
            TvDetailArt(art, width / height, artwork, Modifier.fillMaxSize()) {}
            // Keep a bright still clear at the far edge, with enough shadow behind the synopsis.
            Box(Modifier.fillMaxSize().background(Brush.horizontalGradient(
                0f to ModernBrowseTheme.Canvas, .53f to ModernBrowseTheme.Canvas.copy(alpha = .72f),
                .9f to Color.Transparent,
            )))
            Box(Modifier.fillMaxSize().background(shade))
        }
    }
}

/** What failed or is out of date. A healthy cache says nothing; cache and server tools live under Account. */
private fun tvDetailNotices(page: DetailPageModel?, bar: DetailWatchBar, connection: AuthenticatedConnectionUi, follow: PhoneDetailRecovery?,
    watchLoading: Boolean, activate: (DetailPageAction) -> Unit, onRetryConnection: () -> Unit): List<TvDetailNotice> = buildList {
    if (connection.showNotice) add(TvDetailNotice("connection", connection.title, connection.message, connection.retryLabel, connection.retryEnabled, onRetryConnection))
    else if (!connection.visible && !connection.networkActionsEnabled) connection.networkActionMessage?.let {
        add(TvDetailNotice("paused", "Playback and watch updates paused", it, null, false) {}) }
    bar.retries.forEach { retry -> (retry.target as? WatchBarTarget.Action)?.let { target ->
        val write = target.action.source == com.ferrex.presentation.core.DetailActionKind.RetryWatchWrite
        if (!write && (watchLoading || connection.visible)) return@forEach
        add(TvDetailNotice(if (write) "watch-write" else "watch:${retry.name}", "Watch progress unavailable", retry.reason, retry.name, retry.enabled) { activate(target.action) }) } }
    follow?.let { add(TvDetailNotice("follow", it.label, null, it.actionLabel, it.enabled) { it.onAction?.invoke() }) }
    val retry = page?.recovery?.actions?.firstOrNull { it.kind == DetailPageActionKind.RetryCache }
    val freshness = page?.recovery?.freshness?.takeIf { it.kind == DetailFreshnessKind.StaleOffline || it.kind == DetailFreshnessKind.RecoverableError }
    when {
        page?.emptyState != null -> add(TvDetailNotice("missing", page.emptyState.title, page.emptyState.message, retry?.label, retry?.enabled == true) { retry?.let(activate) })
        freshness != null && !connection.visible -> add(TvDetailNotice("library", freshness.title, freshness.message, retry?.label, retry?.enabled == true) { retry?.let(activate) })
    }
}

private fun DetailPageModel.aboutFacts(result: DetailLoadResult?): List<DetailFactItem> = buildList {
    if (kind == DetailPageKind.Movie || kind == DetailPageKind.Series) subtitle?.takeIf { it.isNotBlank() }?.let { add(DetailFactItem("Tagline", it)) }
    result.genres().takeIf { it.isNotEmpty() }?.let { add(DetailFactItem("Genres", it.joinToString(", "))) }
    addAll(facts.filter { it.value.isNotBlank() && it.label !in setOf("Target file", "TMDB", "TMDB series", "Episode key") })
}

private fun DetailLoadResult?.genres(): List<String> = when (this) {
    is DetailLoadResult.Movie -> detail.genres
    is DetailLoadResult.Series -> detail.series.genres
    else -> emptyList()
}

/** D11 on TV: a movie's or episode's global watch record supplies the toggle, Undo last and Retry. */
internal fun DetailPageModel.withManualWatch(manual: com.ferrex.android.ui.detail.PhoneDetailManualWatch?): DetailPageModel =
    if (manual == null) this else copy(actions = actions.filterNot {
        it.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched)
    } + manual.actions.map { it.first })

/** The global watch record's own actions dispatch to it, never to the page's; a disabled one does nothing. */
internal fun com.ferrex.android.ui.detail.PhoneDetailManualWatch?.claims(action: DetailPageAction,
    run: ((() -> kotlinx.coroutines.Deferred<com.ferrex.android.core.watch.ManualWatchOutcome>) -> Unit)?): Boolean {
    if (this == null || actions.none { it.first == action }) return false
    dispatch(action)?.let { run?.invoke(it) }
    return true
}

private fun DetailPageAction.dispatchDetailAction(
    page: DetailPageModel,
    manualWatch: com.ferrex.android.ui.detail.PhoneDetailManualWatch?,
    onManualWatch: ((() -> kotlinx.coroutines.Deferred<com.ferrex.android.core.watch.ManualWatchOutcome>) -> Unit)?,
    onBack: () -> Unit,
    onRetryCacheSync: () -> Unit,
    onClearSelectedCache: () -> Unit,
    onClearAllCache: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryWatch: () -> Unit,
    onClearProgress: (String) -> Unit,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
    onBulkWatch: ((com.ferrex.android.core.watch.BulkWatchScope, Boolean) -> Unit)? = null,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    playbackContract?.let {
        onPlaybackContract(it)
        return
    }
    if (kind in setOf(DetailPageActionKind.MarkWatched,DetailPageActionKind.MarkUnwatched)) {
        val scope=bulkScope ?: com.ferrex.android.ui.watch.aggregateScope(page)
        if (scope!=null) {onBulkWatch?.invoke(scope,kind==DetailPageActionKind.MarkWatched);return}
    }
    if (manualWatch.claims(this, onManualWatch)) return
    when (kind) {
        DetailPageActionKind.Back -> onBack()
        DetailPageActionKind.RetryCache -> onRetryCacheSync()
        DetailPageActionKind.ClearSelectedCache -> onClearSelectedCache()
        DetailPageActionKind.ClearAllCache -> onClearAllCache()
        DetailPageActionKind.ChangeServer -> onChangeServer()
        DetailPageActionKind.ResetConnection -> onResetConnection()
        DetailPageActionKind.Diagnostics -> onOpenDiagnostics()
        // Undo last is the global watch record's only (above).
        DetailPageActionKind.UndoWatch -> Unit
        DetailPageActionKind.RetryWatch -> onRetryWatch()
        DetailPageActionKind.ClearProgress -> targetId?.let(onClearProgress)
        DetailPageActionKind.MarkWatched,
        DetailPageActionKind.MarkUnwatched -> dispatchWatchToggle(
            page = page,
            onMarkMovieWatched = onMarkMovieWatched,
            onMarkEpisodeWatched = onMarkEpisodeWatched,
            onMarkSeriesWatched = onMarkSeriesWatched,
        )
        DetailPageActionKind.Resume,
        DetailPageActionKind.Play,
        DetailPageActionKind.StartOver -> Unit
    }
}

private fun DetailPageAction.dispatchWatchToggle(
    page: DetailPageModel,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
) {
    val id = targetId ?: return
    val watched = targetWatched ?: (kind == DetailPageActionKind.MarkWatched)
    when (page.kind) {
        DetailPageKind.Movie -> onMarkMovieWatched(id, watched)
        DetailPageKind.Episode -> onMarkEpisodeWatched(id, watched)
        DetailPageKind.Series,
        DetailPageKind.Season -> Unit // Season scope is handled by the atomic bulk confirmation above.
        DetailPageKind.MissingDetail -> Unit
    }
}
