@file:OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)

package com.ferrex.android.ui.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.ui.semantics.selected
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.platform.LocalDensity
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.detail.*
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Explicit phone-only presentation. No membership/playback/watch authority is stored here. */
class PhoneDetailComposition(
    val callerLabel: String?,
    val genres: List<String>,
    val onBack: () -> Unit,
    val onSave: (() -> Unit)?,
    val saveEnabled: Boolean,
    val recovery: List<PhoneDetailRecovery>,
    val technicalDetails: @Composable () -> Unit,
    val secondaryActions: List<PhoneDetailSecondaryAction> = emptyList(),
    val actionNotice: PhoneDetailRecovery? = null,
    val listState: androidx.compose.foundation.lazy.LazyListState? = null,
)
class PhoneDetailSecondaryAction(val label: String, val enabled: Boolean, val onAction: () -> Unit, val testTag: String)
class PhoneDetailRecovery(val label: String, val actionLabel: String? = null, val enabled: Boolean = true, val onAction: (() -> Unit)? = null)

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
    val playback = page.actions.firstOrNull { it.kind == DetailPageActionKind.Resume }
        ?: page.actions.firstOrNull { it.kind == DetailPageActionKind.Play }
    val secondary = page.actions.filter { it.kind !in setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume, DetailPageActionKind.RetryWatch, DetailPageActionKind.Back) }
    // The Detail consumer supplies an immutable global-watch action; Series bulk inference is absent.
    val watchAction = secondary.firstOrNull { it.enabled && it.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched) }
        ?: secondary.firstOrNull { it.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched) }
    val overflowActions = secondary.filterNot { it === watchAction }
    var expanded by rememberSaveable(page.stableKey) { mutableStateOf(false) }
    BoxWithConstraints(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing), contentAlignment = Alignment.TopCenter) {
    val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
    LazyColumn(
        state = composition.listState ?: androidx.compose.foundation.lazy.rememberLazyListState(),
        modifier = Modifier.widthIn(max = 960.dp).fillMaxSize().testTag("phone-compact-detail"),
        contentPadding = PaddingValues(bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "caller") {
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp).heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                IconButton(onClick = composition.onBack, modifier = Modifier.size(48.dp).testTag("phone-detail-back")
                    .semantics { contentDescription = "Back to ${composition.callerLabel ?: "Home"}" }) { BrowseIcon("back") }
                composition.callerLabel?.let { Text("Back to $it", modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium) }
            }
        }
        item(key = "identity") {
            Surface(Modifier.fillMaxWidth(), shape = RoundedCornerShape(12.dp), color = ModernBrowseTheme.Drawer.copy(alpha = .84f),
                shadowElevation = 2.dp, border = BorderStroke(1.dp, Color(0xFF293C44))) {
                Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    val poster: @Composable () -> Unit = {
                        val art = page.hero.foreground ?: page.hero.background
                        val media = if (page.hero.foreground != null) presentation.heroMedia.getOrNull(1) ?: presentation.heroMedia.first() else presentation.heroMedia.first()
                        val aspect = if (page.kind == DetailPageKind.Episode) 16f / 9f else 2f / 3f
                        val artHeight = policy.detailPosterWidth / aspect
                        FerrexDetailMediaObject(
                            art = art, presentation = media.copy(sizing = DetailMediaSizing(policy.detailPosterWidth, artHeight, artHeight, aspect), badges = emptyList(), contentDescription = "${page.title} poster", fallbackLabel = "No poster"),
                            imageResolutions = imageResolutions, imageLoader = imageLoader, serverUrl = serverUrl,
                            modifier = Modifier.width(policy.detailPosterWidth).clip(RoundedCornerShape(8.dp)),
                            showPlaceholderText = false,
                        )
                    }
                    val identity: @Composable () -> Unit = {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(page.title, style = MaterialTheme.typography.headlineSmall.copy(fontSize = 24.sp), modifier = Modifier.testTag("phone-detail-title"))
                            page.subtitle?.let { Text(it, style = MaterialTheme.typography.titleMedium, color = ModernBrowseTheme.Muted) }
                            val metadata = page.metadata.filter { it.kind != DetailMetadataKind.Recovery && it.kind != DetailMetadataKind.WatchState }.map { it.label }.distinct()
                            if (metadata.isNotEmpty()) Text(metadata.joinToString(" · "), style = MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp), modifier = Modifier.testTag("phone-detail-metadata"))
                            if (composition.genres.isNotEmpty()) Text(composition.genres.joinToString(" · "), style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp), modifier = Modifier.testTag("phone-detail-genres"))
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
                    PhoneDetailActions(page.stableKey, playback, watchAction, overflowActions, composition, callbacks)
                    composition.actionNotice?.let { PhoneDetailRecoveryNotice(it) }
                    if (playback != null && playback.playbackContract == null) Text("Playback unavailable", style = MaterialTheme.typography.bodySmall)
                }
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .30f))
        }
        page.overview?.takeIf { it.isNotBlank() && !policy.inlineSynopsis }?.let { synopsis ->
            item(key = "synopsis") { Text(synopsis, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.widthIn(max = 720.dp).padding(horizontal = 12.dp).testTag("phone-detail-synopsis")) }
        }
        if (page.parentLinks.isNotEmpty()) item(key = "parents") {
            FlowRow(Modifier.fillMaxWidth().padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                page.parentLinks.forEach { link -> TextButton(onClick = { callbacks.onOpenDetail(link.route) },
                    modifier = Modifier.heightIn(min = 48.dp)) { Text(link.label) } }
            }
        }
        page.seasonSelector?.let { selector ->
            item(key = "season-selector") {
                Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp)) {
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(selector.entries.firstOrNull { it.stableId == selector.selectedSeasonId }?.title ?: "Episodes", style = MaterialTheme.typography.titleMedium)
                        selector.actions.forEach { action -> TextButton(enabled = action.enabled, onClick = { callbacks.onAction(action) }) { Text(action.label) } }
                    }
                    if (selector.entries.size > 1) LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(selector.entries, key = { it.stableId }) { season ->
                            FilterChip(selected = season.stableId == selector.selectedSeasonId, onClick = { season.route?.let(callbacks.onOpenDetail) },
                                label = { Text(listOfNotNull(season.title, season.badge).joinToString(" · ")) })
                        }
                    }
                }
            }
        }
        // Seasons, episodes and other media rails are user content, not diagnostics.
        page.rails.filter { it.items.isNotEmpty() && !(it.kind == DetailRailKind.Seasons && page.seasonSelector != null) }.forEach { rail ->
            item(key = "content-${rail.stableKey}") {
                PhoneDetailRail(rail, presentation.rails.first { it.stableKey == rail.stableKey },
                    imageResolutions, imageLoader, serverUrl, callbacks)
            }
        }
        item(key = "recovery") {
            Column(Modifier.padding(horizontal = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                composition.recovery.forEach { notice -> PhoneDetailRecoveryNotice(notice) }
                page.actions.firstOrNull { it.kind == DetailPageActionKind.RetryWatch }?.let { action ->
                    PhoneDetailRecoveryNotice(PhoneDetailRecovery("Progress unavailable", "Retry", action.enabled) { callbacks.onAction(action) })
                }
                page.recovery.freshness?.takeIf { it.kind != DetailFreshnessKind.Fresh }?.let { freshness ->
                    val retry = page.recovery.actions.firstOrNull { it.kind == DetailPageActionKind.RetryCache }
                    PhoneDetailRecoveryNotice(PhoneDetailRecovery(when (freshness.kind) {
                        DetailFreshnessKind.Syncing -> freshness.title
                        DetailFreshnessKind.Empty -> "Details unavailable"
                        DetailFreshnessKind.StaleOffline -> "Offline details"
                        else -> "Couldn't update details"
                    }, retry?.let { "Retry" }, retry?.enabled ?: false, retry?.let { { callbacks.onAction(it) } }))
                }
                TextButton(onClick = { expanded = !expanded }, modifier = Modifier.heightIn(min = 48.dp).testTag("phone-detail-details")) { Text(if (expanded) "Hide details" else "Details") }
                if (expanded) {
                    // Original diagnostic and recovery contracts remain reachable without dominating the page.
                    composition.technicalDetails()
                    page.facts.forEach { Text("${it.label}: ${it.value}", style = MaterialTheme.typography.bodySmall) }
                    presentation.slabs.forEach { slab -> FerrexDetailStatusSlab(slab, page.recovery.actions, mode, callbacks) }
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneDetailRecoveryNotice(notice: PhoneDetailRecovery) {
    FlowRow(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(notice.label, modifier = Modifier.align(Alignment.CenterVertically), style = MaterialTheme.typography.bodyMedium)
        if (notice.actionLabel != null && notice.onAction != null) TextButton(onClick = notice.onAction, enabled = notice.enabled, modifier = Modifier.heightIn(min = 48.dp)) { Text(notice.actionLabel) }
    }
}


@Composable
private fun PhoneDetailActions(
    pageKey: String,
    playback: DetailPageAction?,
    watch: DetailPageAction?,
    overflow: List<DetailPageAction>,
    composition: PhoneDetailComposition,
    callbacks: DetailPrimitiveCallbacks,
) {
    var menuOpen by remember(pageKey) { mutableStateOf(false) }
    val canPlay = playback?.enabled == true && playback.playbackContract != null
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        playback?.let { action ->
            MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(primary = ModernBrowseTheme.PlayAction)) {
                FerrexActionButton(label = action.label, role = FerrexActionRole.Primary, onClick = { callbacks.onAction(action) },
                    enabled = canPlay, testTag = "phone-detail-playback", modifier = Modifier.weight(1f).heightIn(min = 48.dp))
            }
        }
        composition.onSave?.let { save ->
            if (!canPlay) FerrexActionButton(label = "Save", role = FerrexActionRole.Primary, onClick = save,
                enabled = composition.saveEnabled, testTag = "detail-save", modifier = Modifier.weight(1f).heightIn(min = 48.dp))
            else IconButton(onClick = save, enabled = composition.saveEnabled,
                modifier = Modifier.size(48.dp).testTag("detail-save").semantics { contentDescription = "Save to collection" }) {
                BrowseIcon("collections", tint = if (composition.saveEnabled) ModernBrowseTheme.Teal else ModernBrowseTheme.Muted)
            }
        }
        watch?.let { action ->
            IconButton(onClick = { callbacks.onAction(action) }, enabled = action.enabled,
                modifier = Modifier.size(48.dp).testTag("phone-detail-watch").semantics { contentDescription = action.label }) {
                PhoneDetailWatchIcon(checked = action.kind == DetailPageActionKind.MarkWatched,
                    color = if (action.enabled) ModernBrowseTheme.Teal else ModernBrowseTheme.Muted)
            }
        }
        if (overflow.isNotEmpty() || composition.secondaryActions.isNotEmpty()) Box {
            IconButton(onClick = { menuOpen = true }, modifier = Modifier.size(48.dp).testTag("phone-detail-more")
                .semantics { contentDescription = "More detail actions" }) { BrowseIcon("more") }
            DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                composition.secondaryActions.forEach { action ->
                    DropdownMenuItem(text = { Text(action.label) }, enabled = action.enabled,
                        onClick = { menuOpen = false; action.onAction() }, modifier = Modifier.testTag(action.testTag))
                }
                overflow.forEach { action ->
                    DropdownMenuItem(text = { Text(action.label) }, enabled = action.enabled,
                        onClick = { menuOpen = false; callbacks.onAction(action) },
                        modifier = Modifier.testTag(DetailPrimitivePresenter.action(pageKey, action, DetailSurfaceInteractionMode.PhoneTouch).testTag))
                }
            }
        }
    }
}

/** Same 24-unit stroke language as the approved header icons. */
@Composable
private fun PhoneDetailWatchIcon(checked: Boolean, color: Color) {
    Canvas(Modifier.size(20.dp)) {
        scale(size.width / 24f, size.height / 24f, pivot = androidx.compose.ui.geometry.Offset.Zero) {
            drawCircle(color, radius = 9f, center = androidx.compose.ui.geometry.Offset(12f, 12f), style = Stroke(1.6f))
            if (checked) drawPath(Path().apply { moveTo(7f, 12f); lineTo(10f, 15f); lineTo(17f, 8f) }, color,
                style = Stroke(1.6f, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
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
) {
    val selection=com.ferrex.android.ui.watch.LocalBulkWatchActions.current?.selection
    val playableRail = rail.items.any { it.playbackContract != null }
    val showSubtitleSlot = playableRail || rail.items.any { !it.subtitle.isNullOrBlank() }
    val showBadgeSlot = rail.items.any { !it.badge.isNullOrBlank() }
    val showProgressSlot = playableRail && rail.items.any { it.progress != null }
    Column(Modifier.fillMaxWidth().testTag(presentation.testTag), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(presentation.title, Modifier.padding(horizontal = 12.dp),
            style = MaterialTheme.typography.titleMedium.copy(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold))
        presentation.emptyOrUnavailableMessage?.let { Text(it, Modifier.padding(horizontal = 12.dp), style = MaterialTheme.typography.bodySmall) }
        val railState = androidx.compose.foundation.lazy.rememberLazyListState()
        LaunchedEffect(rail.stableKey, rail.items.indexOfFirst { it.selected }) {
            rail.items.indexOfFirst { it.selected }.takeIf { it >= 0 }?.let { railState.scrollToItem(it) }
        }
        LazyRow(state = railState, contentPadding = PaddingValues(horizontal = 12.dp, vertical = 3.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            items(rail.items.zip(presentation.items), key = { (_, itemPresentation) -> itemPresentation.renderKey }) { (item, view) ->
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
                        when { chosen -> MaterialTheme.colorScheme.primary; item.selected -> ModernBrowseTheme.Teal; else -> Color(0xFF293C44) }),
                ) {
                    Column(Modifier.padding(6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        FerrexDetailMediaObject(item.art, view.media.copy(badges = emptyList(), sizing = view.media.sizing.copy(minHeight = 0.dp)),
                            resolutions, loader, serverUrl, modifier = Modifier.clip(RoundedCornerShape(7.dp)), showPlaceholderText = false)
                        Text(item.title, style = MaterialTheme.typography.bodyMedium.copy(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium),
                            minLines = 2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (showSubtitleSlot) Text(item.subtitle.orEmpty(), style = MaterialTheme.typography.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp),
                            color = ModernBrowseTheme.Muted, minLines = 2, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        if (showBadgeSlot) Text(item.badge.orEmpty(), style = MaterialTheme.typography.labelSmall,
                            color = ModernBrowseTheme.Teal, minLines = 1, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        item.playbackContract?.takeIf { rail.isAvailable && selection?.active != true }?.let { contract ->
                            TextButton(onClick = { callbacks.onPlaybackContract(contract) }, modifier = Modifier.heightIn(min = 48.dp)
                                .semantics { contentDescription = item.playLabel ?: "Play ${item.title}" }) { Text(item.playLabel ?: "Play") }
                        }
                        item.progress?.let { progress ->
                            LinearProgressIndicator(progress = { progress.coerceIn(0f, 1f) },
                                modifier = Modifier.fillMaxWidth().height(3.dp).semantics { contentDescription = view.progressLabel ?: "${item.title} progress" },
                                color = ModernBrowseTheme.Teal, trackColor = Color(0xFF293C44))
                        }
                        if (showProgressSlot && item.progress == null) Spacer(Modifier.height(3.dp))
                    }
                }
            }
        }
    }
}
