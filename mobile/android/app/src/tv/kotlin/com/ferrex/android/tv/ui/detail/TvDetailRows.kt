package com.ferrex.android.tv.ui.detail

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.BringIntoViewSpec
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.ui.connections.ConnectionAbout
import com.ferrex.android.ui.connections.ConnectionArtwork
import com.ferrex.android.ui.connections.DetailPortrait
import com.ferrex.android.ui.connections.Facts
import com.ferrex.android.ui.connections.creditBand
import com.ferrex.android.ui.connections.creditDrawer
import com.ferrex.android.ui.connections.creditRim
import com.ferrex.android.ui.connections.CreditRailHeading
import com.ferrex.android.ui.connections.DetailCredits
import com.ferrex.android.ui.connections.CreditPosterSlot
import com.ferrex.android.ui.connections.DetailFilmPoster
import com.ferrex.android.ui.connections.DetailRead
import com.ferrex.android.ui.connections.PosterShape
import com.ferrex.android.ui.connections.TurnablePoster
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.focusable
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.detail.DetailFactItem
import com.ferrex.android.core.detail.DetailPageArt
import com.ferrex.android.core.detail.DetailRailItem
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtDisplaySize
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.runtimeFallback
import com.ferrex.android.tv.ui.TvCompactButton
import com.ferrex.android.tv.ui.TvCompactGeometry
import com.ferrex.android.tv.ui.TvCompactText
import com.ferrex.android.tv.ui.TvCompactTextRole
import com.ferrex.android.tv.ui.TvSeeAllCard
import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.TvControlPresentation
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.FerrexMediaArt
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.presentation.core.CouchFocus
import com.ferrex.presentation.core.CouchRow
import com.ferrex.presentation.core.SectionKind

/** What the page's artwork is drawn with. */
internal class TvDetailArtwork(val images: Map<ImageRequestKey, ImageResolution>, val loader: ImageLoader?, val scope: ServerCacheScope)

/** The focused item keeps part of its neighbours on screen, so a rail always shows where it goes on. */
@OptIn(ExperimentalFoundationApi::class)
private val RailScroll = object : BringIntoViewSpec {
    override fun calculateScrollDistance(offset: Float, size: Float, containerSize: Float): Float {
        val lead = size * .4f
        return when {
            offset < lead -> offset - lead
            offset + size + lead > containerSize -> offset + size + lead - containerSize
            else -> 0f
        }
    }
}

/** One row of the page, placed for [TvCouchPage.scrollTarget] with its heading. */
@Composable
internal fun TvDetailRow(row: CouchRow, couch: TvCouchPage, modifier: Modifier = Modifier, title: String? = null,
    content: @Composable () -> Unit) {
    Column(modifier.fillMaxWidth().testTag("tv-detail-row:${row.key}").couchRow(row, couch), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (title != null) {
            when ((row as? CouchRow.Section)?.kind) {
                SectionKind.CAST, SectionKind.CREW, SectionKind.GUEST_CAST ->
                    CreditRailHeading { TvCompactText(title, TvCompactTextRole.Section, maxLines = 1) }
                else -> TvCompactText(title, TvCompactTextRole.Section, maxLines = 1)
            }
        }
        content()
    }
}

/** A rail whose focused item is always composed: the row scrolls to it before it is asked to take focus. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun TvDetailRail(row: CouchRow, couch: TvCouchPage, state: LazyListState, selected: Int, gap: Int,
    modifier: Modifier = Modifier, first: Int = 0, items: LazyListScope.() -> Unit) {
    val focus = couch.view.focus?.takeIf { it.row == row }?.index?.toInt()?.minus(first)?.takeIf { it >= 0 }
    // A rail opens on its selected item, and shows it again when the season or the page changes it.
    LaunchedEffect(row, selected) {
        if (selected >= 0 && focus == null && state.layoutInfo.visibleItemsInfo.none {
                it.index == selected && it.offset >= 0 && it.offset + it.size <= state.layoutInfo.viewportEndOffset
            }) state.scrollToItem(selected)
    }
    LaunchedEffect(focus) {
        if (focus != null && state.layoutInfo.visibleItemsInfo.none { it.index == focus }) state.scrollToItem(focus)
    }
    CompositionLocalProvider(LocalBringIntoViewSpec provides RailScroll) {
        LazyRow(modifier.fillMaxWidth(), state, PaddingValues(end = 24.dp),
            horizontalArrangement = Arrangement.spacedBy(gap.dp), content = items)
    }
}

/** Seasons as tabs. Focus on one shows its episodes; OK opens the season's own controls. */
@Composable
internal fun TvSeasonTabs(seasons: List<DetailRailItem>, selected: Int, couch: TvCouchPage, state: LazyListState, onOptions: () -> Unit) {
    val row = section(SectionKind.SEASONS)
    val focused = couch.holdsRemote && couch.view.focus?.row == row
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        TvDetailRail(row, couch, state, selected, 4, Modifier.weight(1f)) {
            itemsIndexed(seasons, key = { _, season -> season.stableId }) { index, season ->
                val focus = CouchFocus(row, index.toUInt())
                val shown = index == selected
                TvFocusableSurface(onOptions, listOfNotNull(season.title, season.badge).joinToString(". "),
                    Modifier.semantics { this.selected = shown }, enabled = LocalTvFocusAllowed.current,
                    focusRequester = couch.requester(focus), onFocused = { couch.focused(focus) }, selected = shown,
                    presentation = SeasonTab, containerColor = Color.Transparent,
                    contentColor = if (shown) ModernBrowseTheme.Text else ModernBrowseTheme.Muted, testTag = "tv-season:${season.stableId}") {
                    TvCompactText(season.title, TvCompactTextRole.WideTitle, maxLines = 1,
                        color = if (shown) ModernBrowseTheme.Text else ModernBrowseTheme.Muted)
                    season.watchedOf?.let { (watched, total) ->
                        Spacer(Modifier.width(7.dp))
                        if (watched >= total) BrowseIcon("check", size = 12.dp, tint = ModernBrowseTheme.Teal)
                        else if (watched > 0) TvCompactText("$watched/$total", TvCompactTextRole.Metadata, maxLines = 1)
                    }
                }
            }
        }
        // Only while a tab has focus: the one thing here a label cannot say.
        if (focused) TvCompactText("OK for season options", TvCompactTextRole.Metadata, Modifier.padding(start = 12.dp, end = 24.dp), maxLines = 1)
    }
}

private val SeasonTab = TvControlPresentation(34.dp, PaddingValues(horizontal = 12.dp), 14.sp, 4.dp)
private val Card = TvControlPresentation(0.dp, PaddingValues(0.dp), 12.sp, 6.dp)

/** Episodes with their still, name, length and what is left of them. OK opens the episode. */
@Composable
internal fun TvEpisodeRail(row: CouchRow, episodes: List<DetailRailItem>, couch: TvCouchPage, state: LazyListState,
    artwork: TvDetailArtwork, onOpen: (DetailRailItem) -> Unit) {
    TvDetailRail(row, couch, state, episodes.indexOfFirst { it.selected }, 12) {
        itemsIndexed(episodes, key = { _, episode -> episode.stableId }) { index, episode ->
            val focus = CouchFocus(row, index.toUInt())
            TvCard(focus, couch, listOfNotNull(episode.title, episode.subtitle, episode.badge).joinToString(". "),
                Modifier.width(208.dp), "tv-episode:${episode.stableId}", { onOpen(episode) }) { focused ->
                Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).clip(TvCompactGeometry.artShape).cardEdge(focused, episode.selected)) {
                    TvDetailArt(episode.art, 16f / 9f, artwork, Modifier.fillMaxSize()) { BrowseIcon("play", size = 22.dp, tint = ModernBrowseTheme.Muted) }
                    val progress = episode.progress?.coerceIn(0f, 1f) ?: 0f
                    if (progress >= 1f) Box(Modifier.align(Alignment.TopEnd).padding(6.dp).size(18.dp).background(ModernBrowseTheme.Canvas.copy(alpha = .8f), CircleShape),
                        contentAlignment = Alignment.Center) { BrowseIcon("check", size = 12.dp, tint = ModernBrowseTheme.Teal) }
                    else if (progress > 0f) Box(Modifier.align(Alignment.BottomStart).fillMaxWidth().height(3.dp).background(ModernBrowseTheme.Canvas.copy(alpha = .7f))) {
                        Box(Modifier.fillMaxWidth(progress).height(3.dp).background(ModernBrowseTheme.Progress))
                    }
                }
                Column(Modifier.padding(top = 6.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    TvCompactText(episode.shortTitle ?: episode.title, TvCompactTextRole.CardTitle, maxLines = 1)
                    TvCompactText(listOfNotNull(episode.runtimeMinutes?.let { "$it min" }, episode.badge).joinToString(" · "),
                        TvCompactTextRole.Metadata, maxLines = 1, minLines = 1)
                    TvCompactText(episode.subtitle.orEmpty(), TvCompactTextRole.Metadata, maxLines = 2, minLines = 2)
                }
            }
        }
    }
}

/** A verified person can fill the film row. The others remain readable. */
@Composable
internal fun TvPeopleRail(row: CouchRow, people: List<DetailRailItem>, couch: TvCouchPage, state: LazyListState,
    artwork: TvDetailArtwork, credits: DetailCredits? = null, railKey: String = "") {
    val chosen = credits?.portrait?.takeIf { it.rail == railKey }?.index ?: -1
    TvDetailRail(row, couch, state, chosen, 12) {
        itemsIndexed(people, key = { index, person -> "${person.stableId}:$index" }) { index, person ->
            val focus = CouchFocus(row, index.toUInt())
            val id = person.personTmdbId
            val at = id?.let { DetailPortrait(railKey, index, it) }
            val selected = at != null && at == credits?.choice
            val action = if (id == null || credits == null) null else if (selected) "Clear selected credit" else "Show other titles"
            val role = person.subtitle?.takeIf(String::isNotBlank) ?: person.badge
            val label = listOfNotNull(person.title, role, action).joinToString(". ")
            val choose: (() -> Unit)? = if (at == null || credits == null) null else {
                { credits.toggle(at) }
            }
            TvCard(focus, couch, label, Modifier.width(92.dp).semantics { this.selected = selected },
                "tv-person:$index", choose) { focused ->
                Box(Modifier.align(Alignment.CenterHorizontally).size(78.dp).creditRim(selected, focused).clip(CircleShape)) {
                    TvDetailArt(person.art, 1f, artwork, Modifier.fillMaxSize()) {
                        TvCompactText(person.title.initials(), TvCompactTextRole.Heading, color = ModernBrowseTheme.Text.copy(alpha = .92f))
                    }
                }
                Column(Modifier.align(Alignment.CenterHorizontally).padding(top = 6.dp),
                    horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    TvCompactText(person.title, TvCompactTextRole.CardTitle, maxLines = 2,
                        color = if (selected) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
                    role?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 2) }
                }
            }
        }
    }
}

/** The same row key is registered with the shared couch controller. Only
 * explicit selection exposes an empty state or a way to clear the credit. */
internal fun DetailCredits.tvOffset(): Int =
    (if (profile?.about == null) 0 else 1) + (if (matches?.all != null) 1 else 0)
internal fun DetailCredits.tvStart(): Int = if (matches == null) 0 else startIndex + tvOffset()

internal fun DetailCredits.tvSlots(): Int = tvOffset() + matches?.films.orEmpty().size +
    (if (person != null) 1 else 0) + (if (read == DetailRead.Failed) 1 else 0)

@Composable
internal fun TvCreditRow(credits: DetailCredits, couch: TvCouchPage, state: LazyListState, artwork: TvDetailArtwork,
    portraits: LazyListState?) {
    val row = section(SectionKind.RECOMMENDATIONS)
    val films = credits.matches?.films.orEmpty()
    val selected = credits.person
    val art = ConnectionArtwork(artwork.images, artwork.loader)
    val person = credits.profile
    val item = credits.selected
    val first = credits.tvOffset()
    TvDetailRow(row, couch, Modifier.creditBand(portraits, credits.portrait, 24.dp, 18.dp)
        .creditDrawer(credits)
        .padding(vertical = 14.dp)) {
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            val across = maxWidth >= 610.dp
            val coverWidth = if (maxWidth >= 740.dp) 124.dp else 106.dp
            val batch = credits.matches?.all
            val all = batch != null
            val single = !all && across && films.size == 1
            val posterSlots = all || films.any { it.route.mediaType != BrowseMediaType.Episode }
            val headingWidth = if (first > 0 || credits.matches?.team != null) 202.dp else 148.dp
            val captionWidth = (maxWidth - headingWidth - 366.dp).coerceIn(142.dp, 292.dp)
            val heading: @Composable () -> Unit = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Column(Modifier.semantics(mergeDescendants = true) { heading() }) {
                        val team = credits.matches?.team
                        TvCompactText(if (team == null) credits.lead else "In common",
                            TvCompactTextRole.ContinueTitle, color = ModernBrowseTheme.Teal)
                        if (team == null) TvCompactText(credits.title, TvCompactTextRole.Heading, maxLines = 4)
                        else Facts(team, primary = true, showScope = false)
                    }
                    if (person != null && item != null) {
                        val focus = CouchFocus(row, if (all) 1u else 0u)
                        ConnectionAbout(credits.entry, true, item.title, person, { credits.current() && !credits.retiring },
                            credit = credits.credit, stacked = true,
                            titleButton = { open ->
                                TvCompactButton("About", open, enabled = LocalTvFocusAllowed.current,
                                    focusRequester = couch.requester(focus), onFocused = { couch.focused(focus) },
                                    contentDescription = "About ${item.title}", testTag = "person-about") {
                                    BrowseIcon("forward", size = 16.dp, tint = ModernBrowseTheme.Teal)
                                    Spacer(Modifier.width(7.dp))
                                    TvCompactText("About", TvCompactTextRole.Control)
                                }
                            }) {
                            TvDetailArt(item.art, 1f, artwork, Modifier.size(84.dp).clip(CircleShape)) {
                                TvCompactText(item.title.initials(), TvCompactTextRole.Heading, color = ModernBrowseTheme.Muted)
                            }
                        }
                    }
                    if (all) TvCreditAction(couch, 0, "Clear selection", "tv-clear-credit", credits::clear)
                }
            }
            val rail: @Composable () -> Unit = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    when (credits.read) {
                        DetailRead.Ready -> Unit
                        DetailRead.Loading -> TvCompactText("Finding other titles", TvCompactTextRole.Control)
                        DetailRead.Failed -> TvCompactText("Couldn’t load these credits.", TvCompactTextRole.Control)
                        DetailRead.Empty -> TvCompactText("No other titles in your library.", TvCompactTextRole.Control)
                    }
                    TvDetailRail(row, couch, state, credits.startIndex, 16, first = first) {
                        itemsIndexed(films, key = { _, film -> film.key }) { index, film ->
                            val focus = CouchFocus(row, (index + first).toUInt())
                            val still = film.route.mediaType == BrowseMediaType.Episode
                            val wide = still && !posterSlots
                            val width = if (wide) 166.dp else coverWidth
                            val open = { credits.open(film) }
                            val poster: @Composable () -> Unit = {
                                TurnablePoster(film.title, { credits.explore(film) }, open, film,
                                    if (wide) PosterShape.Landscape else PosterShape.Portrait) {
                                    TvCard(focus, couch, film.label, Modifier.width(width), "tv-credit-film-$index", open) { focused ->
                                        if (still && posterSlots) CreditPosterSlot(film, art, Modifier.fillMaxWidth(), focused)
                                        else DetailFilmPoster(film, art, Modifier.fillMaxWidth().cardEdge(focused, false))
                                    }
                                }
                            }
                            val caption: @Composable () -> Unit = {
                                val focused = couch.holdsRemote && couch.view.focus == focus
                                Column(Modifier.width(if (single) captionWidth else width).clearAndSetSemantics { },
                                    verticalArrangement = Arrangement.spacedBy(if (single) 4.dp else 1.dp)) {
                                    TvCompactText(film.title, if (single) TvCompactTextRole.Section else TvCompactTextRole.ContinueTitle,
                                        maxLines = 3, color = if (focused) ModernBrowseTheme.Teal else ModernBrowseTheme.Text)
                                    if (film.timing.isNotEmpty()) TvCompactText(film.timing,
                                        if (single) TvCompactTextRole.Control else TvCompactTextRole.Metadata, color = ModernBrowseTheme.Muted)
                                    film.credit?.let { TvCompactText(it, TvCompactTextRole.Metadata, color = ModernBrowseTheme.Teal) }
                                }
                            }
                            if (single) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                                    poster()
                                    caption()
                                }
                            } else {
                                Column(verticalArrangement = Arrangement.spacedBy(5.dp)) {
                                    poster()
                                    caption()
                                }
                            }
                        }
                        if (credits.read == DetailRead.Failed) item(key = "retry") {
                            TvCreditAction(couch, first, "Try again", "tv-retry-credit") { credits.retry() }
                        }
                        if (batch != null) item(key = "all") {
                            val end = CouchFocus(row, (first + films.size).toUInt())
                            TvSeeAllCard("credits for ${credits.title}", { credits.seeAll(batch) }, couch.requester(end),
                                coverWidth, null, "tv-credit-see-all", enabled = LocalTvFocusAllowed.current) {
                                couch.focused(end)
                            }
                        } else if (selected != null) item(key = "clear") {
                            TvCreditAction(couch, credits.tvSlots() - 1, "Clear selection", "tv-clear-credit") {
                                credits.clear()
                            }
                        }
                    }
                }
            }
            if (across) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
                    Box(Modifier.width(headingWidth)) { heading() }
                    Box(Modifier.weight(1f)) { rail() }
                }
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    heading()
                    rail()
                }
            }
        }
    }
}

@Composable
private fun TvCreditAction(couch: TvCouchPage, index: Int, label: String, tag: String, action: () -> Unit) {
    val focus = CouchFocus(section(SectionKind.RECOMMENDATIONS), index.toUInt())
    TvCompactButton(label, action, enabled = LocalTvFocusAllowed.current,
        focusRequester = couch.requester(focus), onFocused = { couch.focused(focus) }, testTag = tag)
}

/** The whole synopsis and the facts. The hero shows only its first lines. */
@Composable
internal fun TvAbout(overview: String?, facts: List<DetailFactItem>, couch: TvCouchPage) {
    val focus = CouchFocus(CouchRow.About, 0u)
    var focused by remember { mutableStateOf(false) }
    TvFocusableSurface({}, listOfNotNull("About", overview).plus(facts.map { "${it.label}: ${it.value}" }).joinToString(". "),
        Modifier.fillMaxWidth(), enabled = LocalTvFocusAllowed.current, focusRequester = couch.requester(focus),
        onFocused = { couch.focused(focus) }, onFocusStateChanged = { focused = it }, presentation = About,
        containerColor = ModernBrowseTheme.Drawer.copy(alpha = if (focused) .9f else .5f), testTag = "tv-detail-about") {
        overview?.takeIf { it.isNotBlank() }?.let {
            TvCompactText(it, TvCompactTextRole.Control, Modifier.weight(1.5f).align(Alignment.Top).widthIn(max = 560.dp))
            Spacer(Modifier.width(28.dp))
        }
        Column(Modifier.weight(1f).align(Alignment.Top), verticalArrangement = Arrangement.spacedBy(5.dp)) {
            facts.forEach { fact -> Row {
                TvCompactText(fact.label, TvCompactTextRole.Metadata, Modifier.width(96.dp), maxLines = 1)
                TvCompactText(fact.value, TvCompactTextRole.Metadata, color = ModernBrowseTheme.Text)
            } }
        }
    }
}

private val About = TvControlPresentation(0.dp, PaddingValues(16.dp), 12.sp, 8.dp)

/** Something failed or is out of date, with what can be done about it. */
internal class TvDetailNotice(val key: String, val title: String, val message: String?, val action: String?, val enabled: Boolean,
    val onAction: () -> Unit)

@Composable
internal fun TvNoticeRow(notice: TvDetailNotice, focus: CouchFocus, couch: TvCouchPage) {
    Row(Modifier.fillMaxWidth().background(ModernBrowseTheme.Drawer, TvCompactGeometry.artShape).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        when (notice.key) {
            "place" -> BrowseIcon("image", size = 16.dp, tint = ModernBrowseTheme.Teal)
            "story" -> BrowseIcon("story", size = 16.dp, tint = ModernBrowseTheme.Teal)
            else -> BrowseIcon("status", size = 16.dp, tint = ModernBrowseTheme.Copper)
        }
        Column(Modifier.weight(1f)) {
            TvCompactText(notice.title, TvCompactTextRole.CardTitle)
            notice.message?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 2) }
        }
        notice.action?.let { label ->
            TvCompactButton(label, { if (notice.enabled) notice.onAction() }, enabled = LocalTvFocusAllowed.current,
                focusRequester = couch.requester(focus), onFocused = { couch.focused(focus) },
                containerColor = ModernBrowseTheme.DetailsAction, contentColor = if (notice.enabled) ModernBrowseTheme.Text else ModernBrowseTheme.Muted,
                testTag = "tv-detail-notice:${notice.key}")
        }
    }
}

/** An artwork card: focus shows on its picture, so the text under it never shifts. */
@Composable
private fun TvCard(focus: CouchFocus, couch: TvCouchPage, label: String, modifier: Modifier, testTag: String, onOpen: (() -> Unit)?,
    content: @Composable androidx.compose.foundation.layout.ColumnScope.(Boolean) -> Unit) {
    var focused by remember { mutableStateOf(false) }
    if (onOpen == null) {
        // Every cast member stays readable and reachable from the remote.
        // A printed name alone cannot start a search.
        Column(modifier.testTag(testTag).focusRequester(couch.requester(focus))
            .onFocusChanged {
                focused = it.isFocused
                if (it.isFocused) couch.focused(focus)
            }
            .semantics(mergeDescendants = true) { contentDescription = label }
            .focusable(enabled = LocalTvFocusAllowed.current)) { content(focused) }
        return
    }
    TvFocusableSurface(onOpen, label, modifier, enabled = LocalTvFocusAllowed.current, focusRequester = couch.requester(focus),
        onFocused = { couch.focused(focus) }, onFocusStateChanged = { focused = it }, presentation = Card, containerColor = Color.Transparent,
        contentColor = ModernBrowseTheme.Text, showFocusDecoration = false, testTag = testTag) {
        Column(Modifier.fillMaxWidth()) { content(focused) }
    }
}

private fun Modifier.cardEdge(focused: Boolean, selected: Boolean): Modifier = when {
    focused -> border(2.dp, ModernBrowseTheme.Teal, TvCompactGeometry.artShape)
    selected -> border(1.dp, ModernBrowseTheme.Teal.copy(alpha = .55f), TvCompactGeometry.artShape)
    else -> this
}

/** The page's artwork at exactly [aspect], or [placeholder] where there is none. */
@Composable
internal fun TvDetailArt(art: DetailPageArt, aspect: Float, artwork: TvDetailArtwork, modifier: Modifier = Modifier,
    placeholder: @Composable () -> Unit) {
    val media = art.mediaArt
    if (media != null && artwork.loader != null) {
        val shown = remember(media, aspect) { media.copy(displaySize = MediaArtDisplaySize(aspect),
            treatment = media.treatment.copy(grounding = MediaArtGrounding.Flat), targetIdentity = null) }
        val fallback = remember(shown, artwork.scope) { shown.runtimeFallback(artwork.scope.canonicalServerUrl) }
        FerrexMediaArt(shown, art.requestKey?.let(artwork.images::get), artwork.loader, null, modifier, fallback,
            TvCompactGeometry.artShape, showPlaceholderText = false)
    } else Box(modifier.background(ModernBrowseTheme.DetailsAction, TvCompactGeometry.artShape), contentAlignment = Alignment.Center) { placeholder() }
}

private fun String.initials(): String = split(' ').filter { it.isNotBlank() }.let { words ->
    listOfNotNull(words.firstOrNull(), words.drop(1).lastOrNull()).joinToString("") { it.take(1).uppercase() }
}
