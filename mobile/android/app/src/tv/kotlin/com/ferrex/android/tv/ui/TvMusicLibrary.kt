package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.OutlinedTextField
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.android.core.browse.CatalogScreen
import com.ferrex.android.core.playback.service.MusicOutput
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.ui.home.CatalogCover
import com.ferrex.android.ui.home.PersonalLibraries
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.ui.home.PlaylistEditor
import com.ferrex.android.ui.home.kindLabel
import com.ferrex.android.ui.home.schemeLabel
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.connectivity.CatalogTitle
import com.ferrex.presentation.core.CatalogRoute

/** The current shelf determines the shape, independently of the video grid preference. */
internal enum class TvMusicLayout(val aspect: Float) {
    Covers(1f), Artists(1f), Tracks(1f), Videos(16f / 9f);

    fun columns(width: Dp, posterColumns: Int, videoColumns: Int): Int = when (this) {
        Tracks -> 1
        Videos -> videoColumns
        Covers, Artists -> ((width + TvCompactGeometry.gridGap) / (114.dp + TvCompactGeometry.gridGap))
            .toInt().coerceIn(1, posterColumns)
    }

    fun rows(capacity: Int, gap: Int, cell: Int, caption: Int, minimumTrack: Int): TvGridRowWindow {
        if (this == Tracks) return tvGridRowWindow(capacity, gap, minimumTrack, minimumTrack)
        val artwork = (cell / aspect).toInt()
        val height = capacity.coerceAtLeast(1)
        val count = ((height + gap) / (caption + gap + (artwork * .84f).toInt()).coerceAtLeast(1))
            .coerceIn(1, 8)
        val row = ((height - (count - 1) * gap) / count).coerceAtLeast(1)
        return TvGridRowWindow(count, row, row * count + gap * (count - 1))
    }
}

internal fun CatalogScreen.tvMusicLayout(): TvMusicLayout? {
    if (selected?.family != "music") return null
    val section = (visit.route as? CatalogRoute.Children)?.scheme ?: shelf
    return when {
        section in setOf("videos", "music_videos") -> TvMusicLayout.Videos
        section in setOf("songs", "album", "disc", "tracks") || trackRows -> TvMusicLayout.Tracks
        section == "artists" -> TvMusicLayout.Artists
        else -> TvMusicLayout.Covers
    }
}

private val primaryShelves = listOf("albums", "artists", "songs", "videos")

/** Keep navigation in the single existing header. More opens a temporary surface for
 * less frequent views, scoped search, facet values and queue recovery. */
@Composable
internal fun TvMusicHeader(
    libraries: PersonalLibraries,
    base: List<TvButtonAction>,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    toolbarEntry: FocusRequester,
    onMoveDown: () -> Boolean,
) {
    val screen = libraries.screen
    val child = screen.visit.route as? CatalogRoute.Children
    var more by remember(libraries.browser, screen.visit) { mutableStateOf(false) }
    var playlists by remember(libraries.browser, screen.visit) { mutableStateOf(false) }
    val back = { libraries.send(screen.visit, CatalogCommand.Back) }
    if (child != null) BackHandler(onBack = back)
    val actions = buildList {
        add(base.first { it.key == "library" })
        if (child != null) {
            add(TvButtonAction("music-back", "‹ " + schemeLabel(child.scheme), TvActionRole.Back, onSelect = back))
        } else {
            primaryShelves.forEach { shelf ->
                add(TvButtonAction("music-$shelf", schemeLabel(shelf), TvActionRole.Cache,
                    selected = screen.shelf == shelf) {
                    if (!screen.busy && (screen.shelf != shelf || screen.search.isNotEmpty())) {
                        libraries.send(screen.visit, CatalogCommand.Browse(shelf, ""))
                    }
                })
            }
            add(TvButtonAction("music-playlists", "Playlists", TvActionRole.Cache) { if (!screen.busy) playlists = true })
            val other = screen.shelf !in primaryShelves || screen.search.isNotEmpty()
            val label = when {
                screen.search.isNotEmpty() -> "Filter · " + screen.search
                screen.shelf !in primaryShelves && screen.shelf != "library" -> schemeLabel(screen.shelf)
                else -> "Explore"
            }
            add(TvButtonAction("music-more", label, TvActionRole.Cache, selected = other) { if (!screen.busy) more = true })
        }
        addAll(base.filter { it.key in setOf("previous-page", "next-page", "status-more") })
    }
    val surface = TvGridFocusPolicy.SURFACE_TOP_CONTROLS
    val keys = actions.filter { it.enabled }.map { it.key }
    val restored = focusRestorer.restoreItem(surface, keys, "library")
    val allowed = LocalTvFocusAllowed.current
    LaunchedEffect(allowed, autoFocus, restored, more, playlists) {
        if (autoFocus && allowed && !more && !playlists) runCatching { toolbarEntry.requestFocus() }
    }
    Row(Modifier.fillMaxWidth().height(TvBrowseControlsHeight).tvHeaderRow(contextual = true)
        .testTag(FerrexQaTags.Tv.surface(surface))
        .padding(horizontal = TvCompactGeometry.gridSideInset)
        .onPreviewKeyEvent { it.type == KeyEventType.KeyDown && it.key == Key.DirectionDown && onMoveDown() }
        .horizontalScroll(rememberScrollState()).focusGroup()) {
        actions.forEach { action ->
            key(action.key) {
                val page = action.key in setOf("previous-page", "next-page")
                val picker = action.key == "library"
                TvHeaderCell(action.label, action.onSelect,
                    Modifier.width(if (page) 44.dp else if (picker) 164.dp else if (action.key == "music-playlists") 106.dp else 91.dp)
                        .height(TvBrowseControlsHeight),
                    icon = when (action.key) {
                        "next-page" -> "forward"
                        "previous-page" -> "back"
                        else -> null
                    },
                    iconOnly = page, library = picker, selected = action.selected, enabled = action.enabled,
                    focusRequester = if (restored == action.key) toolbarEntry else null,
                    onFocused = { focusRestorer.record(surface, action.key) },
                    testTag = FerrexQaTags.Tv.action(surface, action.key))
            }
        }
    }
    if (playlists) PlaylistEditor(libraries) { playlists = false }
    if (more) TvMusicExplore(libraries) { more = false }
}

@Composable
private fun TvMusicExplore(libraries: PersonalLibraries, close: () -> Unit) {
    val screen = libraries.screen
    val field = remember { FocusRequester() }
    var query by remember { mutableStateOf(screen.search) }
    fun choose(command: CatalogCommand) {
        close()
        libraries.send(screen.visit, command)
    }
    TvScaledDialog(onDismissRequest = close) {
        LazyColumn(Modifier.fillMaxWidth().heightIn(max = 396.dp)
            .background(ModernBrowseTheme.Drawer, RoundedCornerShape(12.dp)).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)) {
            item {
                TvCompactText("Explore · " + schemeLabel(screen.shelf), TvCompactTextRole.Section)
                OutlinedTextField(query, { if (it.toByteArray().size <= 256) query = it },
                    Modifier.fillMaxWidth().focusRequester(field), singleLine = true,
                    placeholder = { TvCompactText("Search this view") })
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    TvCompactButton("Search", { choose(CatalogCommand.Browse(screen.shelf, query)) })
                    if (screen.search.isNotEmpty()) {
                        TvCompactButton("Clear filter", { choose(CatalogCommand.Browse(screen.shelf, "")) })
                    }
                    TvCompactButton("Close", close)
                }
            }
            items(screen.page?.terms.orEmpty().distinct()) { term ->
                TvCompactButton(term, { choose(CatalogCommand.Browse(screen.shelf, term)) },
                    Modifier.fillMaxWidth(), selected = term == screen.search)
            }
            if (screen.controls?.resumeQueue == true) {
                item { TvCompactButton("Resume queue", { choose(CatalogCommand.ResumeQueue) }, Modifier.fillMaxWidth()) }
                if (MusicOutput.selected() == null) {
                    item { TvCompactButton("Move playback here", { choose(CatalogCommand.MoveQueue) }, Modifier.fillMaxWidth()) }
                }
            }
            items(screen.shelves.filterNot { it in primaryShelves }) { shelf ->
                TvCompactButton(if (shelf == "library") "All music" else schemeLabel(shelf),
                    { choose(CatalogCommand.Browse(shelf, "")) }, Modifier.fillMaxWidth(), selected = shelf == screen.shelf)
            }
        }
        LaunchedEffect(Unit) { runCatching { field.requestFocus() } }
    }
}

@Composable
internal fun TvMusicCell(
    libraries: PersonalLibraries,
    title: CatalogTitle,
    layout: TvMusicLayout,
    height: Dp,
    captionHeight: Dp,
    focus: FocusRequester,
    testTag: String,
    onFocused: () -> Unit,
    open: () -> Unit,
    play: (() -> Unit)?,
) {
    val track = layout == TvMusicLayout.Tracks
    val artist = layout == TvMusicLayout.Artists || title.kind == "music.artist"
    val line = title.kindLabel()
    val visit = libraries.screen.visit
    @Composable fun art(modifier: Modifier) {
        Box(modifier.clip(if (artist) CircleShape else RoundedCornerShape(6.dp))
            .background(ModernBrowseTheme.HeaderChosen), contentAlignment = Alignment.Center) {
            val initials = remember(title.title) {
                title.title.trim().split(" ").filter { it.isNotEmpty() }.take(2)
                    .joinToString("") { it.take(1).uppercase() }
            }
            TvCompactText(if (artist) initials else "♪", TvCompactTextRole.Heading,
                color = ModernBrowseTheme.Teal, maxLines = 1)
            CatalogCover(libraries.browser, visit, title, Modifier.fillMaxSize())
        }
    }
    val text = title.title + " · " + line
    Row(Modifier.fillMaxWidth().height(height), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        TvFocusableSurface(open, text, Modifier.weight(1f).fillMaxHeight(), compact = true,
            contentPadding = PaddingValues(4.dp), containerColor = ModernBrowseTheme.Card,
            focusRequester = focus, testTag = testTag, onFocused = onFocused, minHeight = 0.dp) {
            if (track) {
                art(Modifier.fillMaxHeight().aspectRatio(1f))
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    TvCompactText(title.title, TvCompactTextRole.WideTitle, maxLines = 1)
                    TvCompactText(line, TvCompactTextRole.Body, maxLines = 1)
                }
            } else {
                Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
                    Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                        art(Modifier.aspectRatio(layout.aspect))
                    }
                    Column(Modifier.fillMaxWidth().heightIn(max = captionHeight).padding(top = 3.dp),
                        horizontalAlignment = if (artist) Alignment.CenterHorizontally else Alignment.Start) {
                        TvCompactText(title.title, TvCompactTextRole.CardTitle, maxLines = 1)
                        TvCompactText(line, TvCompactTextRole.Metadata, maxLines = 1)
                    }
                }
            }
        }
        if (track && play != null) {
            TvCompactButton("Play", play, role = TvActionRole.Primary, contentDescription = "Play " + title.title,
                onFocused = onFocused)
        }
    }
}
