package com.ferrex.android.ui.home

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import coil.compose.AsyncImage
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.mediaart.*
import com.ferrex.android.ui.components.FerrexCompactMissingPoster
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.components.MediaArtPlaceholderRole
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.collect

/** An independently admitted owner action. Summary/current/forecast facts never create it. */
internal data class PhoneHomeChannelPlayAction(val label: String, val enabled: Boolean, val onPlay: () -> Unit)
internal data class PhoneHomeChannelActions(val onOpen: (() -> Unit)?, val play: PhoneHomeChannelPlayAction? = null)

/** Controlled layout input. Root supplies the complete currently authorized source IDs in saved order, scoped facts and callbacks.
 * The owner retains this list state across Turn board entry/Back and admits each visible-window read.
 * No selection, playback, controller, persistence or summary cache is owned by this leaf.
 */
internal data class PhoneHomeChannelsRowBinding(
    val channelIds: List<String>,
    val presentation: ChannelHomePresentation?,
    val listState: LazyListState,
    val actions: Map<String, PhoneHomeChannelActions>,
    val onVisibleChannels: (List<String>) -> Unit,
    val onChooseChannels: (() -> Unit)? = null,
    val onRetry: (() -> Unit)? = null,
    val viewportReceiver: Any? = null,
)

@Composable
internal fun PhoneHomeChannelsRow(
    rowKey: String,
    title: String,
    binding: PhoneHomeChannelsRowBinding,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    unavailableReason: String? = null,
    modifier: Modifier = Modifier,
) {
    val onVisible by rememberUpdatedState(binding.onVisibleChannels)
    // Lazy item subcomposition can deliver a viewport after the parent read visit retires.
    // Replay the unchanged viewport to its replacement; IDs still pass owner admission.
    LaunchedEffect(binding.listState, binding.channelIds, binding.viewportReceiver) {
        snapshotFlow {
            binding.listState.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String }
                .filter { it in binding.channelIds }.take(20)
        }.distinctUntilChanged().collect { if (it.isNotEmpty()) onVisible(it) }
    }
    val presentation = binding.presentation
    val cards = presentation?.cards.orEmpty().associateBy { it.channelId }
    val unavailable = presentation?.unavailableChannelIds.orEmpty().toSet()
    ModernBrowseTypography {
        Column(modifier.fillMaxWidth().testTag("phone-home-channels:$rowKey")) {
            Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title, Modifier.weight(1f), fontSize = 20.sp, fontWeight = FontWeight.SemiBold, color = ModernBrowseTheme.Text)
                if (unavailableReason != null || presentation?.failure != null || presentation?.supported == false)
                    binding.onRetry?.let { retry -> TextButton(onClick = retry) { Text("Retry") } }
            }
            if (binding.channelIds.isEmpty()) {
                Text(unavailableReason ?: if (presentation?.failure != null || presentation?.supported == false)
                    "Channels unavailable" else "Choose channels for Home", color = ModernBrowseTheme.Muted, fontSize = 14.sp)
                binding.onChooseChannels?.let { choose -> TextButton(onClick = choose) { Text("Choose channels") } }
            } else BoxWithConstraints(Modifier.fillMaxWidth()) {
                val width = minOf(328.dp, maxWidth)
                val density = LocalDensity.current
                // Identical slots for every item/state. Only window/font scale changes geometry.
                val titleHeight = with(density) { 21.sp.toDp() }
                val statusHeight = with(density) { 14.sp.toDp() }
                // Android scales SP nonlinearly: reserve each real line, then add the DP gap.
                val bodyHeight = maxOf(84.dp, with(density) {
                    19.sp.toDp() + 16.sp.toDp() + 17.sp.toDp() + 16.sp.toDp()
                } + 5.dp)
                val faceHeight = maxOf(34.dp, with(density) { 18.sp.toDp() } + 12.dp)
                val actionHeight = maxOf(48.dp, faceHeight)
                val cardHeight = 9.dp + titleHeight + 6.dp + statusHeight + 6.dp + bodyHeight + actionHeight + 2.dp
                LazyRow(state = binding.listState, horizontalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.fillMaxWidth()) {
                    // All explicit IDs remain in saved order; the read-window bound is not a selection cap.
                    items(binding.channelIds, key = { it }) { id ->
                        val denied = id in unavailable || presentation?.supported == false
                        val card = cards[id].takeUnless { denied }
                        PhoneHomeChannelCard(rowKey, id, card, denied, presentation?.failure != null,
                            presentation?.stale == true, binding.actions[id], imageResolutions, imageLoader,
                            Modifier.width(width).height(cardHeight), titleHeight, statusHeight, bodyHeight, actionHeight, faceHeight)
                    }
                }
            }
        }
    }
}

@Composable
private fun PhoneHomeChannelCard(
    rowKey: String, id: String, card: ChannelHomeCardPresentation?, unavailable: Boolean, failed: Boolean,
    stale: Boolean, actions: PhoneHomeChannelActions?, imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?, modifier: Modifier, titleHeight: Dp, statusHeight: Dp, bodyHeight: Dp,
    actionHeight: Dp, faceHeight: Dp,
) {
    val title = card?.title ?: if (unavailable || failed) "Channel unavailable" else "Loading channel"
    val current = card?.current
    val suppliedNext = card?.nextPreview
    // The producer can retain an acknowledged next occurrence even when future forecasting is stale.
    val committedNext = suppliedNext?.occurrenceId != null &&
        (card?.kind == HomeChannelKindV1.Finite || suppliedNext.turnId != null)
    val next = suppliedNext.takeIf { committedNext || (!stale && card?.previewStale != true) }
    val art = current?.let {
        MediaArtObject.forCategory(BrowseImageCategory.Poster,
            it.posterId?.let { poster -> MediaArtRequest(ImageRequestKey(poster, BrowseImageCategory.Poster)) },
            "Missing poster", MediaArtTargetIdentity("home-channel:$rowKey", id, "${it.title} poster"))
    }
    val resolution = art?.requestKey?.let(imageResolutions::get)
    val loaded = art?.let { MediaArtVisualState.from(it, resolution, null) as? MediaArtVisualState.Loaded }
    val status = if (card?.sourceCount == 0) if (current != null) "No sources · Current turn retained" else "No sources" else ""
    val emptyTitle = when {
        unavailable -> "Channel unavailable"
        failed -> "Couldn’t load channel"
        card == null -> "Loading channel…"
        card.acknowledgedState == HomeChannelServerStateV1.Personal(PersonalSessionStatus.Waiting) -> "Waiting for more episodes"
        else -> "No current item"
    }
    Surface(modifier.testTag("phone-home-channel:$id"), color = Color(0xFF111B23),
        shape = RoundedCornerShape(4.dp), border = BorderStroke(1.dp, Color(0xFF293C44))) {
        Box {
            if (loaded != null && imageLoader != null) AsyncImage(model = loaded.url, imageLoader = imageLoader, contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize().graphicsLayer { scaleY = -1f; alpha = .42f }.blur(18.dp))
            if (loaded != null && imageLoader != null) Box(Modifier.matchParentSize().background(Color(0xB80A1117)))
            Column {
                Column(Modifier.fillMaxWidth().clickable(enabled = actions?.onOpen != null, role = Role.Button,
                    onClick = { actions?.onOpen?.invoke() }).semantics {
                    contentDescription = listOfNotNull("Open $title Turn board", current?.let(::channelHomeIdentity),
                        next?.let { "Next ${channelHomeIdentity(it)}" }, status.takeIf { it.isNotEmpty() }).joinToString(". ")
                }.padding(start = 10.dp, end = 10.dp, top = 9.dp)) {
                    Row(Modifier.fillMaxWidth().height(titleHeight), verticalAlignment = Alignment.CenterVertically) {
                        Text(title, Modifier.weight(1f), fontSize = 15.sp, lineHeight = 21.sp, fontWeight = FontWeight.SemiBold,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, color = ModernBrowseTheme.Text)
                        Text("›", Modifier.padding(start = 8.dp), fontSize = 18.sp, color = ModernBrowseTheme.Teal)
                    }
                    Spacer(Modifier.height(6.dp))
                    Text(status, Modifier.fillMaxWidth().height(statusHeight), fontSize = 10.sp, lineHeight = 14.sp,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, color = ModernBrowseTheme.Muted)
                    Spacer(Modifier.height(6.dp))
                    Row(Modifier.fillMaxWidth().height(bodyHeight), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (current != null) Box(Modifier.width(56.dp).height(84.dp).clip(RoundedCornerShape(2.dp))) {
                            if (art != null && imageLoader != null) FerrexMediaArt(art, resolution, imageLoader, "${current?.title} poster",
                                Modifier.fillMaxSize(), shape = RoundedCornerShape(2.dp), placeholderRole = MediaArtPlaceholderRole.CompactMissingPoster)
                            else FerrexCompactMissingPoster(Modifier.fillMaxSize(), "Missing poster")
                        }
                        Column(Modifier.weight(1f)) {
                            ChannelHomeTitleLine(if (current == null) null else "Current", current?.title ?: emptyTitle, false)
                            ChannelHomeMetadata(current)
                            Spacer(Modifier.height(5.dp))
                            ChannelHomeTitleLine("Next", next?.title ?: when {
                                card == null && !failed && !unavailable -> "Loading preview…"
                                stale || card?.previewStale == true -> "Preview needs refresh"
                                else -> "No upcoming item"
                            }, true)
                            ChannelHomeMetadata(next)
                        }
                    }
                }
                Box(Modifier.fillMaxWidth().height(actionHeight + 2.dp).padding(end = 9.dp, bottom = 2.dp), contentAlignment = Alignment.CenterEnd) {
                    // A current item, server Playing state or fresh forecast is never a Play permit.
                    actions?.play?.takeIf { card != null }?.let { play ->
                        Box(Modifier.height(actionHeight).widthIn(min = 48.dp)
                            .clickable(enabled = play.enabled, role = Role.Button, onClick = play.onPlay)
                            .semantics { contentDescription = "${play.label} $title" }
                            .testTag("phone-home-channel-play:$id"), contentAlignment = Alignment.Center) {
                            Row(Modifier.height(faceHeight).background(ModernBrowseTheme.PlayAction.copy(alpha = if (play.enabled) 1f else .4f), RoundedCornerShape(2.dp))
                                .border(1.dp, Color(0xFF52656B), RoundedCornerShape(2.dp)).padding(horizontal = 10.dp, vertical = 6.dp),
                                horizontalArrangement = Arrangement.spacedBy(7.dp), verticalAlignment = Alignment.CenterVertically) {
                                Canvas(Modifier.size(16.dp)) {
                                    drawPath(Path().apply { moveTo(size.width * .22f, size.height * .12f); lineTo(size.width * .88f, size.height * .5f)
                                        lineTo(size.width * .22f, size.height * .88f); close() }, ModernBrowseTheme.Text)
                                }
                                Text(play.label, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1, color = ModernBrowseTheme.Text)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ChannelHomeTitleLine(cue: String?, title: String, next: Boolean) {
    val height = with(LocalDensity.current) { (if (next) 17.sp else 19.sp).toDp() }
    Row(Modifier.fillMaxWidth().height(height), verticalAlignment = Alignment.CenterVertically) {
        cue?.let { Text(it, Modifier.padding(end = 6.dp), fontSize = 10.sp, lineHeight = 14.sp, maxLines = 1, color = ModernBrowseTheme.Muted) }
        Text(title, Modifier.weight(1f), fontSize = if (next) 12.sp else 14.sp, lineHeight = if (next) 17.sp else 19.sp,
            fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, color = ModernBrowseTheme.Text)
    }
}

@Composable
private fun ChannelHomeMetadata(item: ChannelHomeItemPresentation?) {
    val height = with(LocalDensity.current) { 16.sp.toDp() }
    Row(Modifier.fillMaxWidth().height(height), verticalAlignment = Alignment.CenterVertically) {
        item?.seriesTitle?.let { Text(it, Modifier.weight(1f, fill = false), fontSize = 11.sp, lineHeight = 16.sp,
            maxLines = 1, overflow = TextOverflow.Ellipsis, color = ModernBrowseTheme.Muted) }
        item?.episodeLabel?.let { label -> Text(if (item.seriesTitle != null) " · $label" else label,
            fontSize = 11.sp, lineHeight = 16.sp, maxLines = 1, color = ModernBrowseTheme.Muted) }
    }
}

private fun channelHomeIdentity(item: ChannelHomeItemPresentation): String =
    listOfNotNull(item.seriesTitle, item.episodeLabel, item.title).joinToString(" · ")
