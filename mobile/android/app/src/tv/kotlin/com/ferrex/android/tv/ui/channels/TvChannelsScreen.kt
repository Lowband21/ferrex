package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import kotlinx.coroutines.launch
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import com.ferrex.android.core.artwork.ArtworkEntity
import com.ferrex.android.ui.artwork.EntityArtwork
import com.ferrex.android.ui.theme.FerrexDesignTokens

/** TV viewing over the retained shared feature. */
@Composable
internal fun TvChannelsScreen(
    presentation: TvChannelPresentation,
    focus: TvFocusRestorer,
    images: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    onBack: () -> Unit,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    showHeader: Boolean = true,
    directoryList: LazyListState = rememberLazyListState(),
    forecastList: LazyListState = rememberLazyListState(),
    directoryAutoFocus: Boolean = false,
    currentScroll: androidx.compose.foundation.ScrollState = rememberScrollState(),
) {
    val p = presentation
    ModernBrowseTypography {
    MaterialTheme(colorScheme = MaterialTheme.colorScheme.copy(background = ModernBrowseTheme.Canvas)) {
    TvFullScreenSurface(contentPadding = contentPadding) {
        Column(
            Modifier.fillMaxSize().padding(horizontal = TvCompactGeometry.pageSideInset, vertical = TvCompactGeometry.pageVerticalInset),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            if (showHeader || p.board != null) TvCompactText(p.board?.board?.title ?: "Channels", TvCompactTextRole.Heading)
            p.state.failure?.let { TvCompactText(it.displayMessage) }
            if (!p.state.recoveryRestored && p.state.binding != null) TvCompactText("Loading channel recovery…")
            if (p.state.pending != null) TvCompactText(if (p.state.sending) "Updating channel…" else "Action needs recovery")
            if (p.state.failure != null || p.state.pending != null || !p.state.recoveryRestored || p.board == null) {
                TvButtonRow((listOf(
                    TvButtonAction("back", "Back", TvActionRole.Back, onSelect = onBack),
                ) + if (p.state.failure != null || (p.board == null && p.state.status == ChannelFeatureStatus.Ready)) listOf(
                    TvButtonAction("reload", "Reload", TvActionRole.Retry, enabled = p.state.binding != null) { p.actions.reload() },
                ) else emptyList()) + if (p.state.pending?.mutation?.canRetryIdentically == true) listOf(
                    TvButtonAction("retry-original", "Retry original action", TvActionRole.Retry) { p.actions.retryPending() },
                ) else emptyList(), focusRestorer = focus, surfaceKey = "channel-recovery",
                    autoFocus = (p.board == null && p.state.scene.surface != ChannelSurface.Directory) ||
                        (!p.playBound && focus.state.lastTarget(focus.screen)?.surface == "channel-playback"), compact = true)
            }
            when (val board = p.board) {
                is ChannelBoardReadModel.Finite -> ChannelBoard(board.board, p, focus, images, imageLoader, scope,
                    currentLabel = "Saved lineup", futureLabel = "Up next", nextLabel = "Next title", forecastList, currentScroll,
                    modifier = Modifier.weight(1f))
                is ChannelBoardReadModel.Personal -> ChannelBoard(board.board, p, focus, images, imageLoader, scope,
                    currentLabel = "Personal channel", futureLabel = "Up next", nextLabel = "Next turn", forecastList, currentScroll,
                    modifier = Modifier.weight(1f))
                null -> when (p.state.scene.surface) {
                    ChannelSurface.Directory -> Directory(p, focus, directoryList, directoryAutoFocus, Modifier.weight(1f))
                    ChannelSurface.TurnBoard -> TvCompactText(if (p.state.status == ChannelFeatureStatus.Loading) "Loading channel…" else "Channel unavailable")
                    ChannelSurface.Authoring -> TvCompactText("Channel editing unavailable on TV")
                }
            }
        }
    }
    }
    }
}

@Composable
private fun Directory(p: TvChannelPresentation, focus: TvFocusRestorer, list: LazyListState, autoFocus: Boolean, modifier: Modifier) {
    if (p.state.status == ChannelFeatureStatus.Loading) TvCompactText("Loading channels…")
    if (p.model.directory?.items.orEmpty().isEmpty() && p.state.status == ChannelFeatureStatus.Ready) TvCompactText("No channels yet. Create one from a collection on your phone or desktop.")
    val keys = p.model.directory?.items.orEmpty().map { it.id }
    val target = keys.firstOrNull()?.let { focus.restoreItem("channel-directory", keys, it) }
    val allowed = LocalTvFocusAllowed.current
    val lastSurface = focus.state.lastTarget(focus.screen)?.surface
    LazyColumn(modifier.tvCompactFocusViewport(), state = list, contentPadding = PaddingValues(TvCompactGeometry.focusViewportInset),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(p.model.directory?.items.orEmpty(), key = { it.id }) { definition ->
            val requester = remember(definition.id) { FocusRequester() }
            LaunchedEffect(allowed, autoFocus, target) {
                if (allowed && autoFocus && target == definition.id && lastSurface in setOf(null, "channel-directory")) {
                    runCatching { requester.requestFocus() }
                }
            }
            TvCompactButton(definition.title, { p.actions.open(definition.id) }, Modifier.fillMaxWidth(),
                focusRequester = requester,
                contentDescription = listOfNotNull(definition.title, definition.kindLabel, definition.statusLabel, definition.place?.title).joinToString(", "),
                onFocused = { focus.record("channel-directory", definition.id) },
                testTag = "tv-channel:${definition.id}") {
                EntityArtwork(ArtworkEntity("channel", definition.id), definition.title, Modifier.width(88.dp).height(50.dp))
                Spacer(Modifier.width(FerrexDesignTokens.Space.Md))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    TvCompactText(definition.title, TvCompactTextRole.Section, maxLines = 2)
                    TvCompactText(listOfNotNull(definition.kindLabel, definition.statusLabel).joinToString(" · "), TvCompactTextRole.Metadata)
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    definition.place?.title?.let { TvCompactText(it, maxLines = 2) }
                    definition.place?.fraction?.let { position ->
                        LinearProgressIndicator(progress = { position }, color = ModernBrowseTheme.Teal,
                            trackColor = ModernBrowseTheme.DetailsAction, modifier = Modifier.fillMaxWidth(.85f))
                    }
                }
                Spacer(Modifier.width(FerrexDesignTokens.Space.Md))
                TvCompactText("Guide  ›", TvCompactTextRole.Control)
            }
        }
    }
}

@Composable
private fun ChannelBoard(board: ChannelBoardPresentation, p: TvChannelPresentation, focus: TvFocusRestorer,
    images: Map<ImageRequestKey, ImageResolution>, imageLoader: ImageLoader?, scope: ServerCacheScope,
    currentLabel: String, futureLabel: String, nextLabel: String, forecastList: LazyListState, currentScroll: androidx.compose.foundation.ScrollState, modifier: Modifier) {
    val preferred = focus.state.lastTarget(focus.screen)?.surface
    val scrollScope = rememberCoroutineScope()
    val previousEnabled by remember(forecastList) { derivedStateOf { forecastList.canScrollBackward } }
    val laterEnabled by remember(forecastList) { derivedStateOf { forecastList.canScrollForward } }
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
        Column(Modifier.weight(1.15f).verticalScroll(currentScroll), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            TvCompactText(currentLabel, TvCompactTextRole.Section)
            val current = board.current?.items.orEmpty()
            current.firstOrNull()?.let { item ->
                val imageKey = item.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
                val art = rememberTvArtworkMaterial(imageKey, imageKey?.let(images::get), scope, imageLoader)
                TvArtworkReadingPlane(art, Modifier.fillMaxWidth().heightIn(min = 284.dp)) {
                    Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(20.dp)) {
                        TvArtworkForeground(art, item.title, Modifier.width(122.dp).aspectRatio(2f / 3f))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Identity(item, primary = true)
                            TvCompactText(if (item.progressPolicy == ProgressPolicy.Independent) "Channel progress" else "Viewing progress", TvCompactTextRole.Metadata)
                            item.durationMs?.takeIf { it > 0 }?.let {
                                val left = (it - item.positionMs).coerceAtLeast(0)
                                LinearProgressIndicator(progress = { (item.positionMs.toFloat() / it).coerceIn(0f, 1f) },
                                    color = ModernBrowseTheme.Teal, trackColor = ModernBrowseTheme.DetailsAction, modifier = Modifier.fillMaxWidth())
                                TvCompactText("${left / 60_000 + if (left % 60_000 > 0) 1 else 0} min left", TvCompactTextRole.Metadata)
                            }
                            Spacer(Modifier.height(12.dp))
                            PlaybackActions(p, focus, nextLabel, preferred)
                            if (p.detailsBound) DetailsAction(item, p, focus)
                        }
                    }
                }
            } ?: Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                TvCompactText(when {
                    (p.board as? ChannelBoardReadModel.Finite)?.session?.status == FiniteSessionStatus.Exhausted -> "Lineup finished"
                    (p.board as? ChannelBoardReadModel.Personal)?.session?.status == PersonalSessionStatus.Waiting -> "Waiting for new episodes"
                    (p.board as? ChannelBoardReadModel.Personal)?.definition?.sources?.isEmpty() == true -> "Add a series or collection to begin"
                    else -> "Ready to start"
                })
                PlaybackActions(p, focus, nextLabel, preferred)
            }
            current.drop(1).forEach { item ->
                TvCompactText("Then, in this turn", TvCompactTextRole.Metadata)
                MediaRow(item, images, imageLoader, scope)
                if (p.detailsBound) DetailsAction(item, p, focus)
            }
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            TvCompactText(futureLabel, TvCompactTextRole.Section)
            p.state.forecastFailure?.let { TvCompactText(it.displayMessage) }
            val stale = board.forecastStale && p.board is ChannelBoardReadModel.Personal
            if (stale) TvCompactText("Later turns may have changed")
            val forecastActions = buildList {
                if (p.board is ChannelBoardReadModel.Personal && (stale || p.state.forecastFailure != null))
                    add(TvButtonAction("refresh", "Refresh", TvActionRole.Retry) { p.actions.refreshForecast() })
                if (previousEnabled || laterEnabled) {
                    add(TvButtonAction("earlier", "Earlier", TvActionRole.Cache, enabled = previousEnabled) {
                        scrollScope.launch { forecastList.animateScrollToItem((forecastList.firstVisibleItemIndex - 1).coerceAtLeast(0)) }
                    })
                    add(TvButtonAction("later", "Later", TvActionRole.Cache, enabled = laterEnabled) {
                        scrollScope.launch { forecastList.animateScrollToItem((forecastList.firstVisibleItemIndex + 1).coerceAtMost((forecastList.layoutInfo.totalItemsCount - 1).coerceAtLeast(0))) }
                    })
                }
            }
            TvButtonRow(forecastActions, focusRestorer = focus, surfaceKey = "channel-forecast",
                autoFocus = preferred == "channel-forecast", compact = true)
            LazyColumn(Modifier.weight(1f), state = forecastList, verticalArrangement = Arrangement.spacedBy(14.dp)) {
                items(board.future, key = { it.key }) { turn ->
                    // Opening details is read-only. Forecast rows never issue a playback command.
                    turn.items.forEach { item ->
                        if (p.detailsBound && !stale) {
                            val requester = remember(item.key) { FocusRequester() }
                            val allowed = LocalTvFocusAllowed.current
                            val target = focus.state.lastTarget(focus.screen)
                            LaunchedEffect(allowed, target, item.key) {
                                if (allowed && target?.surface == "channel-upcoming" && target.item == item.key)
                                    runCatching { requester.requestFocus() }
                            }
                            TvCompactButton("Details", { p.actions.details(item.key, turn.key) }, Modifier.fillMaxWidth(),
                                contentDescription = "Details for ${item.title}", focusRequester = requester,
                                onFocused = { focus.record("channel-upcoming", item.key) }) {
                                MediaRow(item, images, imageLoader, scope)
                            }
                        } else MediaRow(item, images, imageLoader, scope)
                    }
                    if (turn.partial) TvCompactText("Only part of this turn is shown.", TvCompactTextRole.Metadata)
                }
                if (board.hasMore) item(key = "channel:more-forecast") { TvCompactText("More turns will appear as you watch.") }
                else if (board.future.isEmpty()) item(key = "channel:end") {
                    TvCompactText(if (p.board is ChannelBoardReadModel.Finite) "The lineup stops here." else "No upcoming turns.")
                }
                items(board.notices) { notice -> TvCompactText(notice.message) }
            }
        }
    }
}

@Composable
private fun PlaybackActions(p: TvChannelPresentation, focus: TvFocusRestorer, nextLabel: String, preferred: String?) {
    val elsewhere = p.board?.localPlay?.reason == "channel_playback_owned_by_another_device"
    var confirming by remember(p.model.fence, elsewhere, p.state.mode?.revision) { mutableStateOf(false) }
    if (elsewhere) TvCompactText(if (confirming) "Take control from the other device?" else "Selected on another device", TvCompactTextRole.Metadata)
    if (confirming) {
        TvButtonRow(listOf(
            TvButtonAction("cancel", "Cancel", TvActionRole.Back) { confirming = false },
            TvButtonAction("takeover", "Play here", TvActionRole.Primary, enabled = p.playBound) { confirming = false; p.actions.play() }
        ), focusRestorer = focus, surfaceKey = "channel-takeover", autoFocus = true, compact = true)
        return
    }
    TvButtonRow(listOf(
        TvButtonAction("play", when (p.board?.localPlay?.action) {
            ChannelLocalPlayAction.TakeOver -> "Play here"
            ChannelLocalPlayAction.Start -> if ((p.board as? ChannelBoardReadModel.Finite)?.session?.status == FiniteSessionStatus.Exhausted) "Start again" else "Play channel"
            ChannelLocalPlayAction.Resume -> "Resume"
            ChannelLocalPlayAction.Switch -> "Switch here"
            ChannelLocalPlayAction.RetryCurrent, ChannelLocalPlayAction.RetryRefusedLaunch -> "Retry"
            null -> "Play"
        }, TvActionRole.Primary, enabled = p.playBound) { if (elsewhere) confirming = true else p.actions.play() },
        TvButtonAction("next-turn", nextLabel, TvActionRole.Cache, enabled = (p.nextTurnBound || p.savedAdvanceBound) && !elsewhere) {
            if (p.nextTurnBound) p.actions.nextTurn() else p.actions.advanceSaved()
        },
    ), focusRestorer = focus, surfaceKey = "channel-playback",
        autoFocus = preferred == null || preferred == "channel-playback" || preferred == "channel-takeover", compact = true)
}

@Composable
private fun MediaRow(item: ChannelItemPresentation, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, scope: ServerCacheScope) {
    val imageKey = item.posterId?.let { ImageRequestKey(it, BrowseImageCategory.Poster) }
    val art = rememberTvArtworkMaterial(imageKey, imageKey?.let(images::get), scope, loader)
    TvArtworkReadingPlane(art, Modifier.fillMaxWidth().heightIn(min = 136.dp)) {
        Row(Modifier.fillMaxWidth().padding(14.dp), horizontalArrangement = Arrangement.spacedBy(22.dp), verticalAlignment = Alignment.CenterVertically) {
            TvArtworkForeground(art, item.title, Modifier.width(72.dp).aspectRatio(2f / 3f))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) { Identity(item, false) }
        }
    }
}

@Composable
private fun Identity(item: ChannelItemPresentation, primary: Boolean) {
    item.seriesTitle?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 2) }
    item.episodeLabel?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
    Text(item.title, style = MaterialTheme.typography.titleMedium.copy(fontSize = if (primary) 24.sp else 16.sp,
        lineHeight = if (primary) 28.sp else 22.sp, fontWeight = FontWeight.SemiBold),
        color = ModernBrowseTheme.Text, maxLines = 3, overflow = TextOverflow.Ellipsis)
}

@Composable
private fun DetailsAction(item: ChannelItemPresentation, p: TvChannelPresentation, focus: TvFocusRestorer) {
    val requester = remember(item.key) { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    val target = focus.state.lastTarget(focus.screen)
    LaunchedEffect(allowed, target, item.key) {
        if (allowed && target?.surface == "channel-current" && target.item == item.key) runCatching { requester.requestFocus() }
    }
    TvCompactButton("Details", { p.actions.details(item.key) }, focusRequester = requester,
        contentDescription = "Details for ${item.title}", onFocused = { focus.record("channel-current", item.key) })
}
