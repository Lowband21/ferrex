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
    fun admittedKey(key: String?): String? {
        val index = indexByKey[key?.removeSuffix(":play")] ?: return null
        val (member, identity) = occurrences[index]
        if (member.availability.status != "available") return null
        return if (key?.endsWith(":play") == true && wide && onPlay != null && playable(member)) "${identity.renderKey}:play" else identity.renderKey
    }
    val remembered = restorer.restorationState.rememberedTarget(restorer.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item
    val fallback = firstAvailable?.let { index ->
        val (member, identity) = occurrences[index]
        if (wide && onPlay != null && playable(member)) "${identity.renderKey}:play" else identity.renderKey
    }
    val target = admittedKey(remembered) ?: fallback
    val allowed = LocalTvFocusAllowed.current
    val lifetime = remember(occurrences, scope, restorer, wide, directoryPreview) { TvGridCompositionLifetime() }
    val currentLifetime by rememberUpdatedState(lifetime)
    val currentAllowed by rememberUpdatedState(allowed)
    val registry = remember(lifetime) { TvComposedGridFocus() }
    DisposableEffect(lifetime) { onDispose { lifetime.attached = false } }
    fun current() = lifetime.attached && currentLifetime === lifetime && currentAllowed
    RestoreComposedGridFocus(registry, grid, allowed, autoFocus, target, indexByKey[target?.removeSuffix(":play")], restorer)
    ObserveComposedGridFocus(registry, occurrences.size, indexByKey)
    BoxWithConstraints(modifier) {
    val columns = if (wide) {
        if (directoryPreview) TvCompactGeometry.directoryPreviewColumns else TvCompactGeometry.inspectionColumns
    } else tvPosterColumns(maxWidth, maximum = if (directoryPreview) 5 else TvCompactGeometry.posterColumns)
    LazyVerticalGrid(
        columns = GridCells.Fixed(columns), state = grid,
        modifier = Modifier.fillMaxSize().tvCompactFocusViewport().testTag(FerrexQaTags.Tv.surface(TvGridFocusPolicy.SURFACE_CARDS)).onPreviewKeyEvent { event ->
            val focused = restorer.state.lastTarget(restorer.screen)?.item
            val index = indexByKey[focused?.removeSuffix(":play")] ?: -1
            event.type == KeyEventType.KeyDown && when (event.key) {
                Key.DirectionUp -> index in 0 until columns && (onMoveUp?.invoke() ?: false)
                Key.DirectionLeft -> index >= 0 && index % columns == 0 &&
                    (!wide || focused?.endsWith(":play") == true || onPlay == null || !playable(occurrences[index].first)) && (onMoveLeft?.invoke() ?: false)
                else -> false
            }
        },
        contentPadding = PaddingValues(TvCompactGeometry.focusGutter + TvCompactGeometry.focusViewportInset),
        horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
        verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
    ) {
        items(occurrences, key = { it.second.focusKey }) { (member, identity) ->
            // Rich cache projection happens only for composed lazy members, never over the whole collection.
            val card = cardForMember(member)
            val entry = card?.toPosterEntry() ?: TvPosterEntry(
                stableKey = member.itemKey, title = member.title, subtitle = member.subtitle.orEmpty(), tertiary = null,
                imageKey = null, publicFallbackPath = null, route = null, artworkNotLoaded = true,
            )
            val detailsKey = identity.renderKey
            val playKey = "$detailsKey:play"
            val available = member.availability.status == "available"
            val detailsRequester = rememberComposedGridRequester(registry, detailsKey, available, entryFocusRequester.takeIf { detailsKey == target })
            val canPlay = wide && onPlay != null && available && playable(member)
            val playRequester = if (wide) rememberComposedGridRequester(registry, playKey, canPlay, entryFocusRequester.takeIf { playKey == target }) else null
            if (wide) {
                TvCollectionWideCard(entry, card?.let(presentation), images, imageLoader, scope,
                    detailsRequester = detailsRequester, playRequester = playRequester,
                    onDetailsFocused = { if (current()) restorer.record(TvGridFocusPolicy.SURFACE_CARDS, detailsKey) },
                    onPlayFocused = { if (current()) restorer.record(TvGridFocusPolicy.SURFACE_CARDS, playKey) },
                    onDetails = { if (current() && available) onMember(member) }, onPlay = onPlay?.takeIf { canPlay }?.let { play -> { if (current()) play(member) } },
                    detailsTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, detailsKey),
                    playTag = FerrexQaTags.Tv.action(TvGridFocusPolicy.SURFACE_CARDS, playKey),
                    modifier = Modifier.fillMaxWidth(), playLabel = playLabel(member), detailsEnabled = available)
            } else {
                TvPosterCard(entry, images, imageLoader, scope, detailsRequester,
                    onFocused = { if (current()) restorer.record(TvGridFocusPolicy.SURFACE_CARDS, detailsKey) },
                    onSelect = { if (current() && available) onMember(member) }, modifier = Modifier.fillMaxWidth(), density = TvPosterCardDensity.DenseGrid,
                    testTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, detailsKey), enabled = available)
            }
        }
    }
    }
}
