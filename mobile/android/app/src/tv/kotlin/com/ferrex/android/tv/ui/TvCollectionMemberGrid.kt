package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.testTag
import coil.ImageLoader
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.collections.CollectionMember
import com.ferrex.android.core.image.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaRailIdentityResolver
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.qa.FerrexQaTags

/** Occurrence identity survives cold metadata, hydration and Wide/Posters changes. */
@Composable
internal fun TvCollectionMemberGrid(
    members: List<CollectionMember>,
    cardForMember: (CollectionMember) -> LibraryMediaCard?,
    wide: Boolean,
    directoryPreview: Boolean,
    images: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    restorer: TvFocusRestorer,
    grid: LazyGridState,
    autoFocus: Boolean,
    onMember: (CollectionMember) -> Unit,
    onPlay: ((CollectionMember) -> Unit)?,
    presentation: (LibraryMediaCard) -> BrowseMediaPresentation?,
    playable: (CollectionMember) -> Boolean,
    playLabel: (CollectionMember) -> String,
    modifier: Modifier = Modifier,
    entryFocusRequester: FocusRequester? = null,
    onMoveUp: (() -> Boolean)? = null,
    onMoveLeft: (() -> Boolean)? = null,
) {
    // Rebuild immutable occurrence lookup only when membership changes. Metadata and focus do not scan it.
    val occurrences = remember(members) {
        members.zip(MediaRailIdentityResolver.assign(TvGridFocusPolicy.SURFACE_CARDS, members.map { it.itemKey }))
    }
    val indexByKey = remember(occurrences) { occurrences.mapIndexed { i, pair -> pair.second.renderKey to i }.toMap() }
    val firstAvailable = remember(occurrences) { occurrences.indexOfFirst { it.first.availability.status == "available" }.takeIf { it >= 0 } }
    val currentOnPlay by rememberUpdatedState(onPlay)
    val currentPlayable by rememberUpdatedState(playable)
    // Focus history changes on every D-pad move. Only this derived value reads it, so the grid body
    // and its composed cells do not recompose unless the resolved entry target itself changes.
    val targetState = remember(occurrences, indexByKey, firstAvailable, wide, restorer) {
        derivedStateOf {
            fun canPlay(member: CollectionMember) = wide && currentOnPlay != null && currentPlayable(member)
            fun admittedKey(key: String?): String? {
                val index = indexByKey[key?.removeSuffix(":play")] ?: return null
                val (member, identity) = occurrences[index]
                if (member.availability.status != "available") return null
                return if (key?.endsWith(":play") == true && canPlay(member)) "${identity.renderKey}:play" else identity.renderKey
            }
            val remembered = restorer.restorationState.rememberedTarget(restorer.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item
            val fallback = firstAvailable?.let { index ->
                val (member, identity) = occurrences[index]
                if (canPlay(member)) "${identity.renderKey}:play" else identity.renderKey
            }
            admittedKey(remembered) ?: fallback
        }
    }
    val allowed = LocalTvFocusAllowed.current
    val lifetime = remember(occurrences, scope, restorer, wide, directoryPreview) { TvGridCompositionLifetime() }
    val currentLifetime = rememberUpdatedState(lifetime)
    val currentAllowed = rememberUpdatedState(allowed)
    val registry = remember(lifetime) { TvComposedGridFocus() }
    DisposableEffect(lifetime) { onDispose { lifetime.attached = false } }
    // One guard instance per lifetime: cell callbacks capture a stable value and stay memoized.
    val current: () -> Boolean = remember(lifetime) {
        { lifetime.attached && currentLifetime.value === lifetime && currentAllowed.value }
    }
    RestoreDerivedGridFocus(registry, grid, allowed, autoFocus, targetState, { indexByKey[it?.removeSuffix(":play")] }, restorer)
    ObserveComposedGridFocus(registry, occurrences.size, indexByKey)
    BoxWithConstraints(modifier) {
    val columns = if (wide) {
        // The directory preview's caps shape its pane; the full grid's caps keep their physical width.
        if (directoryPreview) tvWideColumns(maxWidth, maximum = TvCompactGeometry.directoryPreviewColumns) else tvWideColumns(maxWidth)
    } else if (directoryPreview) tvPosterColumns(maxWidth, maximum = 5) else tvPosterColumns(maxWidth)
    LazyVerticalGrid(
        columns = GridCells.Fixed(columns), state = grid,
        modifier = Modifier.fillMaxSize().tvPageTop(grid, restorer::cancelPendingFocusForNavigation).tvCompactFocusViewport().testTag(FerrexQaTags.Tv.surface(TvGridFocusPolicy.SURFACE_CARDS)).onPreviewKeyEvent { event ->
            val focused = restorer.state.lastTarget(restorer.screen)?.item
            val index = indexByKey[focused?.removeSuffix(":play")] ?: -1
            event.type == KeyEventType.KeyDown && when (event.key) {
                Key.DirectionUp -> index in 0 until columns && (onMoveUp?.invoke() ?: false)
                Key.DirectionLeft -> index >= 0 && index % columns == 0 &&
                    (!wide || focused?.endsWith(":play") == true || onPlay == null || !playable(occurrences[index].first)) && (onMoveLeft?.invoke() ?: false)
                else -> false
            }
        },
        horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
        verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
    ) {
        items(occurrences, key = { it.second.focusKey }) { (member, identity) ->
            // Rich cache projection happens only for composed lazy members, never over the whole collection.
            // The card lookup reads live cache/hydration state, so it runs each pass; only the pure
            // projection of that value is remembered, keeping the cell's entry param equal.
            val card = cardForMember(member)
            val entry = remember(card, member) {
                card?.toPosterEntry() ?: TvPosterEntry(
                    stableKey = member.itemKey, title = member.title, subtitle = member.subtitle.orEmpty(), tertiary = null,
                    imageKey = null, publicFallbackPath = null, route = null, artworkNotLoaded = true,
                )
            }
            val detailsKey = identity.renderKey
            val playKey = "$detailsKey:play"
            val available = member.availability.status == "available"
            // A target move flips only the old and new cells' entry requester attachment.
            val isEntry by remember(targetState, detailsKey) { derivedStateOf { targetState.value == detailsKey } }
            val detailsRequester = rememberComposedGridRequester(registry, detailsKey, available, entryFocusRequester.takeIf { isEntry })
            val canPlay = wide && onPlay != null && available && playable(member)
            val playRequester = if (wide) {
                val isPlayEntry by remember(targetState, playKey) { derivedStateOf { targetState.value == playKey } }
                rememberComposedGridRequester(registry, playKey, canPlay, entryFocusRequester.takeIf { isPlayEntry })
            } else null
            val posterResolution = images.posterResolution(entry)
            val backdropResolution = images.backdropResolution(entry)
            if (wide) {
                TvCollectionWideCard(entry, card?.let(presentation), posterResolution, backdropResolution, imageLoader, scope,
                    detailsRequester = detailsRequester, playRequester = playRequester,
                    onDetailsFocused = { if (current()) restorer.record(TvGridFocusPolicy.SURFACE_CARDS, detailsKey) },
                    onPlayFocused = { if (current()) restorer.record(TvGridFocusPolicy.SURFACE_CARDS, playKey) },
                    onDetails = { if (current() && available) onMember(member) }, onPlay = onPlay?.takeIf { canPlay }?.let { play -> { if (current()) play(member) } },
                    detailsTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, detailsKey),
                    playTag = FerrexQaTags.Tv.action(TvGridFocusPolicy.SURFACE_CARDS, playKey),
                    modifier = Modifier.fillMaxWidth(), playLabel = playLabel(member), detailsEnabled = available)
            } else {
                TvPosterCard(entry, posterResolution, backdropResolution, imageLoader, scope, detailsRequester,
                    onFocused = { if (current()) restorer.record(TvGridFocusPolicy.SURFACE_CARDS, detailsKey) },
                    onSelect = { if (current() && available) onMember(member) }, modifier = Modifier.fillMaxWidth(), density = TvPosterCardDensity.DenseGrid,
                    testTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, detailsKey), enabled = available)
            }
        }
    }
    }
}
