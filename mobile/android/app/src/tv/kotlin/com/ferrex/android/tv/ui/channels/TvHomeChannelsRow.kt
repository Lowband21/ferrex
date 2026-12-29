package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.progressFor
import com.ferrex.android.ui.components.MobileMediaProgressBar
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.flow.distinctUntilChanged

internal fun tvHomeChannelFocusKeys(binding: TvHomeChannelsRowBinding): List<String> = if (!binding.isCurrent()) emptyList() else binding.channelIds.flatMap { id ->
    buildList {
        if (binding.actions[id]?.onOpen != null) add("$id:open")
        if (binding.actions[id]?.play?.enabled == true) add("$id:play")
    }
}

internal fun tvHomeChannelVisibleIds(selected: List<String>, visible: List<Any>): List<String> =
    visible.filterIsInstance<String>().filter { it in selected }.take(20)

internal fun tvHomeActivateChannel(binding: TvHomeChannelsRowBinding, id: String, play: Boolean) {
    if (!binding.isCurrent() || id !in binding.channelIds) return
    val action = binding.actions[id] ?: return
    if (play) action.play?.takeIf { it.enabled }?.onPlay?.invoke() else action.onOpen?.invoke()
}

/** Controlled 138×224 dp card at normal text size. Root alone chooses membership, authority and operations. */
@Composable
internal fun TvHomeChannelsRow(rowKey: String, title: String, binding: TvHomeChannelsRowBinding,
    images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, scope: ServerCacheScope,
    focus: TvFocusRestorer, autoFocus: Boolean, unavailableReason: String? = null) {
    val surface = "home-row:$rowKey"
    val keys = tvHomeChannelFocusKeys(binding)
    // Home focus history changes on every D-pad move; derive this row's restore target so other rails'
    // moves do not recompose it. The binding still recomposes through its own inputs (ON_RESUME etc.).
    val target = remember(focus, surface, keys) { derivedStateOf { keys.firstOrNull()?.let { focus.restoreItem(surface, keys, it) } } }.value
    val requesters = remember(binding.ownerKey, keys) { keys.associateWith { FocusRequester() } }
    val allowed = LocalTvFocusAllowed.current
    val onVisible by rememberUpdatedState(binding.onVisibleChannels)
    val current by rememberUpdatedState(binding.isCurrent)
    // Read visits can change while focus ownership and the actual viewport stay put.
    LaunchedEffect(binding.ownerKey, binding.listState, binding.channelIds, binding.viewportReceiver) {
        snapshotFlow { tvHomeChannelVisibleIds(binding.channelIds, binding.listState.layoutInfo.visibleItemsInfo.map { it.key }) }
            .distinctUntilChanged().collect { ids -> if (current() && ids.isNotEmpty()) onVisible(ids) }
    }
    RestoreTvHomeRailFocus(binding.ownerKey to binding.listState, keys, target, allowed && autoFocus,
        visibleKeys = { binding.listState.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String }
            .flatMap { listOf("$it:open", "$it:play") } },
        reveal = { index -> binding.listState.scrollToItem(binding.channelIds.indexOf(keys[index].substringBeforeLast(':'))) },
        request = { key -> if (current()) runCatching { requesters[key]?.let { it.requestFocus(); true } ?: false }.getOrDefault(false) else false },
        layoutReady = { binding.listState.layoutInfo.visibleItemsInfo.isNotEmpty() })
    val presentation = binding.presentation
    val cards = presentation?.cards.orEmpty().associateBy { it.channelId }
    val denied = presentation?.unavailableChannelIds.orEmpty().toSet()
    Column(Modifier.fillMaxWidth().testTag("tv-home-channels:$rowKey"), verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.homeHeadingGap)) {
        Row(Modifier.fillMaxWidth().padding(TvCompactGeometry.homeLabelPadding), verticalAlignment = Alignment.CenterVertically) {
            TvCompactText(title, TvCompactTextRole.Section, Modifier.weight(1f))
            if (unavailableReason != null || presentation?.failure != null || presentation?.supported == false)
                binding.onRetry?.let { retry -> TvCompactButton("Retry", { if (current()) retry() }, testTag = "tv-home-channels-retry:$rowKey") }
        }
        if (binding.channelIds.isEmpty()) TvCompactText(
            unavailableReason ?: "No channels selected", modifier = Modifier.padding(TvCompactGeometry.homeLabelPadding),
        )
        else LazyRow(state = binding.listState, horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
            contentPadding = TvCompactGeometry.homeRailPadding, modifier = Modifier.fillMaxWidth().focusGroup()) {
            items(binding.channelIds, key = { it }) { id ->
                val unavailable = id in denied || presentation?.supported == false
                TvHomeChannelCard(rowKey, id, cards[id].takeUnless { unavailable }, unavailable,
                    presentation?.failure != null, presentation?.loading != false, presentation?.stale == true,
                    binding.actions[id], images, loader, scope, binding.placements[id].progressFor(cards[id]), binding.placements[id]?.title,
                    binding.placements[id]?.poster?.takeIf { !unavailable && cards[id] != null },
                    requesters["$id:open"], requesters["$id:play"],
                    onFocused = { key -> if (current()) focus.record(surface, key) },
                    onOpen = { tvHomeActivateChannel(binding, id, false) }, onPlay = { tvHomeActivateChannel(binding, id, true) })
            }
        }
    }
}

@Composable
private fun TvHomeChannelCard(row: String, id: String, card: ChannelHomeCardPresentation?, unavailable: Boolean,
    failed: Boolean, loading: Boolean, stale: Boolean, actions: TvHomeChannelActions?, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope, progress: Float?, loadingTitle: String?,
    poster: com.ferrex.android.core.artwork.ArtworkVariant?, openFocus: FocusRequester?, playFocus: FocusRequester?,
    onFocused: (String) -> Unit, onOpen: () -> Unit, onPlay: () -> Unit) {
    val title = card?.title ?: if (unavailable || failed) "Channel unavailable" else loadingTitle ?: "Loading channel…"
    val item = card?.current
    val next = card?.disclosedNext(stale)
    val featured = item ?: next
    val empty = when {
        unavailable -> "Channel unavailable"
        failed -> "Couldn’t load channel"
        card == null && loading -> "Loading current…"
        card?.acknowledgedState == HomeChannelServerStateV1.Personal(PersonalSessionStatus.Waiting) -> "Waiting for more episodes"
        card?.acknowledgedState == HomeChannelServerStateV1.Finite(FiniteSessionStatus.Exhausted) -> "Lineup finished"
        card?.sourceCount == 0 -> "No programmes scheduled"
        else -> "No current programme"
    }
    val key = featured?.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
    val art = rememberTvArtworkMaterial(key, key?.let(images::get), scope, loader,
        "Missing poster", reflectionEnabled = false)
    val semantic = listOfNotNull(if (actions?.onOpen != null) "Open $title" else title,
        item?.let { "Current ${homeIdentity(it)}" } ?: empty.takeIf { card != null && next == null },
        next?.let { "Next ${homeIdentity(it)}" }).joinToString(". ")
    val density = LocalDensity.current
    val textHeight = with(density) { 102.sp.toDp() }.coerceAtLeast(102.dp)
    val textWidth = with(density) { 80.sp.toDp() }.coerceAtLeast(80.dp)
    Surface(Modifier.width(58.dp + textWidth).height(122.dp + textHeight).testTag("tv-home-channel:$id"), shape = RoundedCornerShape(4.dp),
        color = ModernBrowseTheme.Card, border = BorderStroke(1.dp, ModernBrowseTheme.CardLine)) {
        Column(Modifier.fillMaxSize()) {
            TvFocusableSurface(onClick = onOpen, semanticLabel = semantic, enabled = actions?.onOpen != null,
                focusRequester = openFocus, onFocused = { onFocused("$id:open") }, compact = true,
                modifier = Modifier.fillMaxWidth().weight(1f), contentPadding = PaddingValues(0.dp),
                containerColor = Color.Transparent, containerShape = RoundedCornerShape(0.dp),
                testTag = "tv-home-channel:$id:open") {
                Column(Modifier.fillMaxWidth()) {
                    Box(Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 5.dp), contentAlignment = Alignment.Center) {
                        Box(Modifier.size(56.dp, 84.dp), contentAlignment = Alignment.Center) {
                            if (card != null) {
                                if (poster != null) com.ferrex.android.ui.artwork.ArtworkImage(poster,
                                    com.ferrex.android.core.artwork.ArtworkSlot.Poster, title, Modifier.fillMaxSize(), channelCover = true)
                                else if (featured != null && key != null && loader != null && images[key] !is ImageResolution.Failed) {
                                    TvArtworkForeground(art, "${featured.title} poster", Modifier.fillMaxSize())
                                } else com.ferrex.android.ui.artwork.ChannelCover(title, Modifier.fillMaxSize())
                                progress?.let { MobileMediaProgressBar(it, "$title progress", Modifier.align(Alignment.BottomCenter)) }
                            }
                        }
                    }
                    Column(Modifier.padding(horizontal = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            ChannelText(title, 12, 16, Modifier.weight(1f), strong = true)
                            if (actions?.onOpen != null) ChannelText("›", 12, 16, color = ModernBrowseTheme.Teal)
                        }
                        if (card != null) {
                            if (item != null || next == null) ChannelSummary("Now", item, empty)
                            if (next != null) ChannelSummary("Next", next, empty)
                        }
                    }
                }
            }
            Box(Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, bottom = 3.dp), contentAlignment = Alignment.CenterStart) {
                actions?.play?.let { play -> TvCompactButton(play.label, onPlay, enabled = play.enabled,
                    role = TvActionRole.Primary, focusRequester = playFocus, onFocused = { onFocused("$id:play") },
                    testTag = "tv-home-channel:$id:play", contentDescription = "${play.label} $title",
                    containerColor = ModernBrowseTheme.PlayAction) {
                    Canvas(Modifier.size(12.dp)) { drawPath(Path().apply {moveTo(size.width*.25f,size.height*.1f);lineTo(size.width*.9f,size.height*.5f);lineTo(size.width*.25f,size.height*.9f);close()},ModernBrowseTheme.OnPlayAction) }
                    Spacer(Modifier.width(6.dp)); ChannelText(play.label, 12, 16, color = ModernBrowseTheme.OnPlayAction)
                } }
            }
        }
    }
}

@Composable
private fun ChannelSummary(cue: String, item: ChannelHomeItemPresentation?, empty: String) {
    Column {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            ChannelText(cue, 10, 15, color = ModernBrowseTheme.Muted)
            ChannelText(item?.title ?: empty, 12, 16, Modifier.weight(1f), strong = true)
        }
        item?.let { value -> Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            value.seriesTitle?.let { ChannelText(it, 10, 15, Modifier.weight(1f, fill = false), color = ModernBrowseTheme.Muted) }
            value.episodeLabel?.let { ChannelText((if(value.seriesTitle != null) " · " else "") + it.replace(" ", ""), 10, 15, color = ModernBrowseTheme.Muted) }
        } }
    }
}

@Composable
private fun ChannelText(text: String, size: Int, line: Int, modifier: Modifier = Modifier,
    strong: Boolean = false, maxLines: Int = 1, color: Color = ModernBrowseTheme.Text) = androidx.compose.material3.Text(text,
    modifier, color = color, fontSize = size.sp, lineHeight = line.sp, fontWeight = if (strong) FontWeight(550) else FontWeight.Normal,
    maxLines = maxLines, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)

private fun homeIdentity(item: ChannelHomeItemPresentation) = listOfNotNull(item.seriesTitle, item.episodeLabel, item.title).joinToString(" · ")
