@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.ferrex.android.ui.detail

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.platform.LocalDensity
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.connections.ConnectionArtwork
import com.ferrex.android.ui.connections.DetailCreditGrid
import com.ferrex.android.ui.connections.CreditRailHeading
import com.ferrex.android.ui.connections.DetailCredits
import com.ferrex.android.ui.connections.DetailPortrait
import com.ferrex.android.ui.connections.DetailRead
import com.ferrex.android.ui.connections.rememberDetailCredits
import com.ferrex.android.ui.connections.PhonePoster
import com.ferrex.android.ui.connections.PosterShape
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.presentation.core.BarControl
import com.ferrex.presentation.core.BarRoom
import com.ferrex.presentation.core.BarScope
import com.ferrex.presentation.core.DetailEffect
import kotlinx.coroutines.flow.collect

private val PageMaxWidth = 960.dp
private val PageInset = 12.dp

// The growing drawer changes the scroll limit under a standard spring.
// Track its actual edge for the same short movement as the covers. Use
// the portrait's foot until a drawer just below the fold is measured.
private suspend fun LazyListState.revealCredit(index: Int, portrait: String?, inset: Int) {
    withFrameNanos { }
    val key = portrait?.let { "content-$it" }
    fun edge(): Int? {
        val layout = layoutInfo
        val drawer = layout.visibleItemsInfo.firstOrNull { it.key == "detail-credits" && it.index == index }
        if (drawer != null) return drawer.offset
        val person = layout.visibleItemsInfo.firstOrNull { it.key == key } ?: return null
        return person.offset + person.size + layout.mainAxisItemSpacing
    }
    val start = edge()
    if (start == null) {
        animateScrollToItem(index, -inset)
        return
    }
    scroll {
        animate(start.toFloat(), inset.toFloat(), animationSpec = tween(216)) { position, _ ->
            edge()?.let { scrollBy(it - position) }
        }
    }
}

/** Explicit phone-only presentation. No membership/playback/watch authority is stored here. */
class PhoneDetailComposition(
    val callerLabel: String?,
    val genres: List<String>,
    val onBack: () -> Unit,
    val onSave: (() -> Unit)?,
    val saveEnabled: Boolean,
    val recovery: List<PhoneDetailRecovery>,
    val technicalDetails: @Composable () -> Unit,
    val onSeasonAction: (DetailPageAction) -> Unit,
    val secondaryActions: List<PhoneDetailSecondaryAction> = emptyList(),
    val actionNotice: PhoneDetailRecovery? = null,
    val listState: androidx.compose.foundation.lazy.LazyListState? = null,
    val onConnections: (() -> Unit)? = null,
    val onCatchUp: (() -> Unit)? = null,
    val catchUpReason: String? = null,
    val onFindPlace: (() -> Unit)? = null,
    val watchLoading: Boolean = false,
    val watchReadIssue: PhoneDetailRecovery? = null,
    val playsFrom: PlaysFrom? = null,
)
/** A control beside the page's Rust actions; [control] says which, so the bar places it. */
class PhoneDetailSecondaryAction(val control: BarControl, val label: String, val enabled: Boolean, val onAction: () -> Unit, val testTag: String)
/** [rereads]: the action only reads, so the page does it by itself once the server is back. */
class PhoneDetailRecovery(val label: String, val actionLabel: String? = null, val enabled: Boolean = true,
    val rereads: Boolean = false, val onAction: (() -> Unit)? = null)

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneCompactDetail(
    page: DetailPageModel,
    composition: PhoneDetailComposition,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    serverUrl: String,
    callbacks: DetailPrimitiveCallbacks,
    modifier: Modifier = Modifier,
) {
    val mode = DetailSurfaceInteractionMode.PhoneTouch
    val presentation = remember(page) { DetailPrimitivePresenter.stage(page, mode) }
    val itemTag: (WatchBarItem) -> String? = { item -> when (val target = item.target) {
        is WatchBarTarget.Extra -> target.extra.testTag
        is WatchBarTarget.Action -> DetailPrimitivePresenter.action(page.stableKey, target.action, mode).testTag
    } }
    var expanded by rememberSaveable(page.stableKey) { mutableStateOf(false) }
    BoxWithConstraints(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing), contentAlignment = Alignment.TopCenter) {
    val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
    val barWidth = rememberPhoneBarWidth(minOf(maxWidth, PageMaxWidth) - PageInset * 2)
    val current by rememberUpdatedState(composition)
    val bar = remember(
        page.actions, page.kind, composition.onSave != null, composition.saveEnabled,
        composition.secondaryActions, composition.onFindPlace != null,
        composition.onCatchUp != null, composition.catchUpReason, barWidth,
    ) {
        detailWatchBar(page.actions.filterNot { it.kind == DetailPageActionKind.Back }, buildList {
            if (composition.onSave != null) add(WatchBarExtra.save(composition.saveEnabled, null) { current.onSave?.invoke() })
            // The bar needs these before fitting so it reserves a single More
            // button even on a first visit with no other overflow actions.
            if (composition.onFindPlace != null) {
                add(WatchBarExtra(BarControl.FindPlace, "Find my place", testTag = "phone-detail-find-place") {
                    current.onFindPlace?.invoke()
                })
            }
            if (composition.onCatchUp != null) {
                add(WatchBarExtra(BarControl.CatchUp, "Catch me up", composition.catchUpReason == null,
                    composition.catchUpReason, "phone-detail-catch-up") { current.onCatchUp?.invoke() })
            }
            composition.secondaryActions.forEach { action -> add(WatchBarExtra(action.control, action.label, action.enabled, testTag = action.testTag, onSelect = action.onAction)) }
        }, page.kind.barScope, BarRoom.COMPACT, barWidth)
    }
    val seasonOptions = remember(page.seasonSelector?.actions, bar.primary, bar.retries) {
        val primary = (bar.primary?.target as? WatchBarTarget.Action)?.action
        val season = detailWatchBar(page.seasonSelector?.actions.orEmpty(), emptyList(), BarScope.EPISODES, BarRoom.COMPACT)
        (season.list + season.retries).filterNot { item ->
            val action = (item.target as? WatchBarTarget.Action)?.action ?: return@filterNot false
            when (action.role) {
                DetailActionRole.Primary -> primary?.enabled == true && action.enabled &&
                    action.targetId != null && action.targetId == primary.targetId &&
                    action.effect is DetailEffect.Play && primary.effect is DetailEffect.Play &&
                    action.effect.start == primary.effect.start
                DetailActionRole.Retry -> bar.retries.any { (it.target as? WatchBarTarget.Action)?.action?.source == action.source }
                else -> false
            }
        }
    }
    val scroll = composition.listState ?: androidx.compose.foundation.lazy.rememberLazyListState()
    val credits = rememberDetailCredits(page, related = true)
    if (credits != null) DetailCreditGrid(credits, ConnectionArtwork(imageResolutions, imageLoader), tv = false)
    val rails = page.rails.filter { it.items.isNotEmpty() && !(it.kind == DetailRailKind.Seasons && page.seasonSelector != null) }
    val opening = rails.takeWhile { it.kind == DetailRailKind.Seasons || it.kind == DetailRailKind.Episodes ||
        it.kind == DetailRailKind.SiblingEpisodes }.size
    val preceding = credits?.insertAfter(rails, opening) ?: opening
    val profileStates = remember(page.stableKey) { mutableMapOf<String, LazyListState>() }
    fun profiles(key: String) = profileStates.getOrPut(key) { LazyListState() }
    val synopsis = page.overview?.takeIf { it.isNotBlank() && !policy.inlineSynopsis }
    val creditIndex = 2 + listOf(synopsis != null, page.parentLinks.isNotEmpty(), page.seasonSelector != null).count { it } + preceding
    val offset = with(LocalDensity.current) {
        when {
            credits?.portrait == null -> 36.dp
            policy.shortHeight -> 14.dp
            else -> 176.dp
        }.roundToPx()
    }
    LaunchedEffect(scroll, credits) {
        if (credits != null) scroll.interactionSource.interactions.collect { drag ->
            if (drag is DragInteraction.Start) credits.moved()
        }
    }
    LaunchedEffect(credits, credits?.request, credits?.read, credits?.retiring, creditIndex) {
        if (credits == null || !credits.visible || credits.retiring || !credits.reveal) return@LaunchedEffect
        if (credits.request == 0) {
            // A return reads the row again before restoring the original film.
            if (credits.matches == null) return@LaunchedEffect
            val saved = credits.position(scroll.layoutInfo.viewportSize)
            // The new films and this effect arrive in the same composition.
            // Anchor the next layout, which includes the height of the films.
            scroll.requestScrollToItem(creditIndex, -(saved?.top ?: offset))
        } else {
            val target = credits.portrait?.rail?.let { key ->
                scroll.layoutInfo.visibleItemsInfo.firstOrNull { it.key == "content-$key" }
            }
            val room = if (target == null || policy.shortHeight) offset
                else (target.size + scroll.layoutInfo.mainAxisItemSpacing).coerceAtMost(scroll.layoutInfo.viewportSize.height / 3)
            scroll.revealCredit(creditIndex, credits.portrait?.rail, room)
        }
        credits.revealed()
    }
    val relatedIndex = creditIndex - preceding + rails.size + if (credits?.visible == true) 1 else 0
    LaunchedEffect(credits, credits?.related, credits?.read, relatedIndex) {
        if (credits == null || !credits.returnRelated || credits.related.isEmpty() ||
            credits.read == DetailRead.Loading) return@LaunchedEffect
        val saved = credits.position(scroll.layoutInfo.viewportSize, forRelated = true)
        scroll.requestScrollToItem(relatedIndex, -(saved?.top ?: offset))
        credits.revealed()
    }
    composition.actionNotice?.let { PhoneDetailRecoveryNotice(it) }
    composition.recovery.forEach { notice -> PhoneDetailRecoveryNotice(notice) }
    if (!composition.watchLoading && bar.retries.isEmpty()) {
        if (composition.watchReadIssue != null) PhoneDetailRecoveryNotice(composition.watchReadIssue, FeedbackKind.Issue)
        else page.statusNote?.let { FerrexFeedback("Watch progress", it, FeedbackKind.Issue) }
    }
    bar.retries.forEach { retry ->
        val write = (retry.target as? WatchBarTarget.Action)?.action?.source == com.ferrex.presentation.core.DetailActionKind.RetryWatchWrite
        if (!write && composition.watchLoading) return@forEach
        PhoneDetailRecoveryNotice(PhoneDetailRecovery(page.statusNote ?: "Progress unavailable", "Retry", retry.enabled) {
            retry.select(callbacks.onAction)
        }, if (write) FeedbackKind.Alert else FeedbackKind.Issue)
    }
    // This compact page already has a title, even if the library cache is still empty.
    page.recovery.freshness?.takeIf {
        it.kind == DetailFreshnessKind.StaleOffline || it.kind == DetailFreshnessKind.RecoverableError
    }?.let { freshness ->
        val retry = page.recovery.actions.firstOrNull { it.kind == DetailPageActionKind.RetryCache }
        PhoneDetailRecoveryNotice(PhoneDetailRecovery(when (freshness.kind) {
            DetailFreshnessKind.StaleOffline -> "Offline details"
            else -> "Couldn't update details"
        }, retry?.let { "Retry" }, retry?.enabled ?: false, rereads = true, retry?.let { { callbacks.onAction(it) } }),
            FeedbackKind.WarningToast)
    }

    PhonePageColumn(
        state = scroll,
        // Inset the scroll layer once. Some older Android renderers clip its
        // trailing edge when a full-window layer is reused on a return visit.
        modifier = Modifier.widthIn(max = PageMaxWidth).fillMaxSize().padding(horizontal = PageInset),
        listModifier = Modifier.testTag("phone-compact-detail"),
        contentPadding = PaddingValues(bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "caller") {
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                IconButton(onClick = composition.onBack, modifier = Modifier.size(48.dp).testTag("phone-detail-back")
                    .semantics { contentDescription = "Back to ${composition.callerLabel ?: "Home"}" }) { BrowseIcon("back") }
                composition.callerLabel?.let { Text("Back to $it", modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
                    maxLines = 2, overflow = TextOverflow.Ellipsis) }
            }
        }
        item(key = "identity") {
            Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val poster: @Composable () -> Unit = {
                    val art = page.hero.foreground ?: page.hero.background
                    val media = if (page.hero.foreground != null) presentation.heroMedia.getOrNull(1) ?: presentation.heroMedia.first() else presentation.heroMedia.first()
                    val aspect = if (page.kind == DetailPageKind.Episode) 16f / 9f else 2f / 3f
                    val artHeight = policy.detailPosterWidth / aspect
                    val open = composition.onConnections
                    val target = if (open == null) Modifier else Modifier
                        .testTag("phone-detail-connection-art")
                        .clickable(role = Role.Button, onClickLabel = "Connections for ${page.title}", onClick = open)
                    PhonePoster(page.title, page.route ?: page.stableKey, open,
                        onSave = composition.onSave?.takeIf { composition.saveEnabled }, shape = PosterShape.Full,
                    ) { actions ->
                        Box(Modifier.width(policy.detailPosterWidth).clip(RoundedCornerShape(8.dp)).then(actions).then(target)) {
                            FerrexDetailMediaObject(
                                art = art, presentation = media.copy(
                                    sizing = DetailMediaSizing(policy.detailPosterWidth, artHeight, artHeight, aspect),
                                    badges = emptyList(), contentDescription = "${page.title} poster", fallbackLabel = "No poster"),
                                imageResolutions = imageResolutions, imageLoader = imageLoader, serverUrl = serverUrl,
                                modifier = Modifier.fillMaxWidth(), showPlaceholderText = false,
                            )
                        }
                    }
                }
                val identity: @Composable () -> Unit = {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(page.title, style = MaterialTheme.typography.headlineSmall.copy(fontSize = 24.sp), modifier = Modifier.testTag("phone-detail-title"))
                        page.subtitle?.let { Text(it, style = MaterialTheme.typography.titleMedium, color = ModernBrowseTheme.Muted) }
                        val metadata = page.metadata.filter { it.kind != DetailMetadataKind.Recovery && it.kind != DetailMetadataKind.WatchState }.map { it.label }.distinct()
                        if (metadata.isNotEmpty()) Text(metadata.joinToString(" · "), style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp), modifier = Modifier.testTag("phone-detail-metadata"))
                        if (composition.genres.isNotEmpty()) Text(composition.genres.joinToString(" · "), style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp), modifier = Modifier.testTag("phone-detail-genres"))
                        PlaysFromLine(composition.playsFrom)
                        if (policy.inlineSynopsis) page.overview?.takeIf { it.isNotBlank() }?.let {
                            Text(it, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.widthIn(max = 720.dp).testTag("phone-detail-synopsis"))
                        }
                    }
                }
                if (policy.stackDetailIdentity) {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        poster()
                        identity()
                    }
                } else {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
                        poster()
                        Box(Modifier.weight(1f)) { identity() }
                    }
                }
                PhoneWatchBar(bar, itemTag) { it.select(callbacks.onAction) }
                bar.primary?.takeIf { !it.enabled }?.let { Text(it.reason ?: "Playback unavailable", style = MaterialTheme.typography.bodySmall) }
            }
        }
        synopsis?.let {
            item(key = "synopsis") { Text(synopsis, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.widthIn(max = 720.dp - PageInset * 2).testTag("phone-detail-synopsis")) }
        }
        if (page.parentLinks.isNotEmpty()) item(key = "parents") {
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                page.parentLinks.forEach { link -> TextButton(onClick = { callbacks.onOpenDetail(link.route) },
                    modifier = Modifier.heightIn(min = 48.dp)) { Text(link.label) } }
            }
        }
        page.seasonSelector?.let { selector ->
            item(key = "season-selector") {
                val shown = selector.entries.indexOfFirst { it.stableId == selector.selectedSeasonId }
                val selected = selector.entries.getOrNull(shown)
                Row(Modifier.fillMaxWidth().testTag("phone-detail-seasons"), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (selector.entries.size > 1) {
                        val chips = androidx.compose.foundation.lazy.rememberLazyListState()
                        LaunchedEffect(shown) { if (shown >= 0) chips.animateScrollToItem(shown) }
                        LazyRow(Modifier.weight(1f), state = chips, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            items(selector.entries, key = { it.stableId }) { season ->
                                FilterChip(selected = season.stableId == selector.selectedSeasonId, onClick = { season.route?.let(callbacks.onOpenDetail) },
                                    label = { Text(listOfNotNull(season.title, season.badge).joinToString(" · ")) })
                            }
                        }
                    } else Text(listOfNotNull(selected?.title ?: "Episodes", selected?.badge).joinToString(" · "),
                        Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                    if (selected != null) key(selected.stableId) {
                        PhoneWatchMenu(seasonOptions, "phone-season-more", itemTag, season = selected.title) {
                            it.select(composition.onSeasonAction)
                        }
                    }
                }
            }
        }
        fun androidx.compose.foundation.lazy.LazyListScope.railItem(rail: DetailRail) {
            item(key = "content-${rail.stableKey}") {
                PhoneDetailRail(rail, presentation.rails.first { it.stableKey == rail.stableKey },
                    imageResolutions, imageLoader, serverUrl, callbacks, credits,
                    if (rail.cardKind == DetailRailCardKind.Profile) profiles(rail.stableKey) else null,
                    seriesEpisodes = page.seasonSelector != null && rail.kind == DetailRailKind.Episodes)
            }
        }
        rails.take(preceding).forEach { railItem(it) }
        if (credits != null && credits.visible) {
            item(key = "detail-credits") {
                val selected = credits.portrait
                val presentationItem = presentation.rails.firstOrNull { it.stableKey == selected?.rail }
                    ?.items?.getOrNull(selected?.index ?: -1)
                key(selected?.rail) {
                    PhoneCreditRow(credits, ConnectionArtwork(imageResolutions, imageLoader), policy.shortHeight,
                        scroll, selected?.let { profiles(it.rail) }, presentationItem, serverUrl)
                }
            }
        }
        rails.drop(preceding).forEach { railItem(it) }
        if (credits != null && credits.current() && credits.related.isNotEmpty()) {
            item(key = "detail-related") {
                PhoneRelatedRow(credits, ConnectionArtwork(imageResolutions, imageLoader), scroll, policy.shortHeight)
            }
        }
        item(key = "recovery") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton(onClick = { expanded = !expanded }, modifier = Modifier.heightIn(min = 48.dp).testTag("phone-detail-details")) { Text(if (expanded) "Hide details" else "Details") }
                if (expanded) {
                    // Original diagnostic and recovery contracts remain reachable without dominating the page.
                    composition.technicalDetails()
                    page.facts.forEach { Text("${it.label}: ${it.value}", style = MaterialTheme.typography.bodySmall) }
                    presentation.slabs.forEach { slab ->
                        Text(listOf(slab.title, slab.message).filter(String::isNotBlank).joinToString(" · "),
                            modifier = Modifier.testTag(slab.testTag), style = MaterialTheme.typography.bodySmall)
                    }
                    page.recovery.actions.filter { it.kind != DetailPageActionKind.Back }.forEach { action ->
                        TextButton(enabled = action.enabled, onClick = { callbacks.onAction(action) }) { Text(action.label) }
                    }
                    page.rails.filter { it.items.isEmpty() }.forEach { rail ->
                        FerrexDetailRail(rail, presentation.rails.first { it.stableKey == rail.stableKey }, imageResolutions, imageLoader, serverUrl, mode, callbacks)
                    }
                }
            }
        }
    }
    }
}

@Composable
internal fun PhoneDetailRecoveryNotice(notice: PhoneDetailRecovery, kind: FeedbackKind = FeedbackKind.Alert) {
    val action = if (notice.actionLabel != null && notice.onAction != null)
        FerrexStatusAction(notice.actionLabel, enabled = notice.enabled, rereads = notice.rereads, onClick = notice.onAction) else null
    FerrexFeedback(notice.label, kind = kind, action = action)
}

/** Phone-only card material. Identity/order and activation stay with the shared page/presenter. */
@Composable
private fun PhoneDetailRail(
    rail: DetailRail,
    presentation: DetailRailPresentation,
    resolutions: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?,
    serverUrl: String,
    callbacks: DetailPrimitiveCallbacks,
    credits: DetailCredits?,
    portraits: LazyListState?,
    seriesEpisodes: Boolean,
) {
    val selection=com.ferrex.android.ui.watch.LocalBulkWatchActions.current?.selection
    val playableRail = rail.items.any { it.playbackContract != null }
    val showSubtitleSlot = playableRail || rail.items.any { !it.subtitle.isNullOrBlank() }
    val showBadgeSlot = rail.items.any { !it.badge.isNullOrBlank() }
    val showProgressSlot = playableRail && rail.items.any { it.progress != null }
    Column(Modifier.fillMaxWidth().testTag(presentation.testTag), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        // The season tabs already introduce this carousel.
        if (!seriesEpisodes) {
            val titleStyle = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, lineHeight = 22.sp,
                fontWeight = FontWeight.SemiBold)
            if (rail.cardKind == DetailRailCardKind.Profile) {
                CreditRailHeading { Text(presentation.title, style = titleStyle) }
            } else Text(presentation.title, style = titleStyle)
        }
        presentation.emptyOrUnavailableMessage?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
        val railState = portraits ?: androidx.compose.foundation.lazy.rememberLazyListState()
        val active = credits?.portrait?.takeIf { it.rail == rail.stableKey }
        LaunchedEffect(active) {
            if (active != null && railState.layoutInfo.visibleItemsInfo.none {
                    it.index == active.index && it.offset >= 0 && it.offset + it.size <= railState.layoutInfo.viewportEndOffset
                }) railState.scrollToItem((active.index - 1).coerceAtLeast(0))
        }
        LaunchedEffect(rail.stableKey, rail.items.indexOfFirst { it.selected }) {
            rail.items.indexOfFirst { it.selected }.takeIf { it >= 0 }?.let { railState.scrollToItem(it) }
        }
        LazyRow(state = railState, contentPadding = PaddingValues(vertical = 3.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            itemsIndexed(rail.items.zip(presentation.items), key = { index, pair -> "$index:${pair.second.renderKey}" }) { index, (item, view) ->
                if (rail.cardKind == DetailRailCardKind.Profile) {
                    val portrait = item.personTmdbId?.let { DetailPortrait(rail.stableKey, index, it) }
                    PhoneCreditPortrait(item, view, credits, portrait, resolutions, loader, serverUrl)
                    return@itemsIndexed
                }
                val selectable=item.route?.takeIf {it.mediaType==com.ferrex.android.core.browse.BrowseMediaType.Episode}
                val chosen=selectable?.let {selection?.selected(it)}==true
                val toggle={selectable?.let {selection?.toggle(it)};Unit}

                Surface(
                    modifier = Modifier.width(view.media.sizing.width).testTag(view.testTag)
                        .semantics(mergeDescendants = true) { contentDescription = view.contentDescription; selected=chosen }
                        .then(if (view.activatable) Modifier.combinedClickable(role = Role.Button,
                            onClick={if(selection?.active==true && selectable!=null) toggle() else callbacks.onRailItemActivated(rail,item)},
                            onLongClick=if(selectable!=null) toggle else null,onLongClickLabel=if(selectable!=null) "Select ${item.title}" else null) else Modifier),
                    shape = RoundedCornerShape(10.dp), color = ModernBrowseTheme.Drawer.copy(alpha = .84f),
                    shadowElevation = 2.dp, border = BorderStroke(
                        if (chosen || item.selected) 2.dp else 1.dp,
                        when { chosen -> MaterialTheme.colorScheme.primary; item.selected -> ModernBrowseTheme.Teal; else -> ModernBrowseTheme.CardLine }),
                ) {
                    Column(Modifier.padding(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        val play = item.playbackContract?.takeIf { rail.isAvailable && selection?.active != true }
                        val label = item.playLabel ?: "Play ${item.title}"
                        Box {
                            FerrexDetailMediaObject(item.art, view.media.copy(badges = emptyList(), sizing = view.media.sizing.copy(minHeight = 0.dp)),
                                resolutions, loader, serverUrl, modifier = Modifier.clip(RoundedCornerShape(7.dp)), showPlaceholderText = false)
                            if (seriesEpisodes && play != null) {
                                IconButton(
                                    onClick = { callbacks.onPlaybackContract(play) },
                                    modifier = Modifier.align(Alignment.BottomEnd).size(48.dp)
                                        .testTag("phone-episode-play-${item.stableId}").semantics { contentDescription = label },
                                    colors = IconButtonDefaults.iconButtonColors(containerColor = ModernBrowseTheme.Canvas.copy(alpha = .82f)),
                                ) { BrowseIcon("play") }
                            }
                        }
                        Text(item.title, style = MaterialTheme.typography.bodyMedium.copy(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium),
                            minLines = 2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (showSubtitleSlot) Text(item.subtitle.orEmpty(), style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp),
                            color = ModernBrowseTheme.Muted, minLines = 2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (showBadgeSlot) Text(item.badge.orEmpty(), style = MaterialTheme.typography.labelSmall,
                            color = ModernBrowseTheme.Teal, minLines = 1, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (!seriesEpisodes && play != null) {
                            TextButton(onClick = { callbacks.onPlaybackContract(play) }, modifier = Modifier.heightIn(min = 48.dp)
                                .semantics { contentDescription = label }) { Text(item.playLabel ?: "Play") }
                        }
                        item.progress?.let { progress ->
                            LinearProgressIndicator(progress = { progress.coerceIn(0f, 1f) },
                                modifier = Modifier.fillMaxWidth().height(3.dp).semantics { contentDescription = view.progressLabel ?: "${item.title} progress" },
                                color = ModernBrowseTheme.Progress, trackColor = ModernBrowseTheme.CardLine)
                        }
                        if (showProgressSlot && item.progress == null) Spacer(Modifier.height(3.dp))
                    }
                }
            }
        }
    }
}
