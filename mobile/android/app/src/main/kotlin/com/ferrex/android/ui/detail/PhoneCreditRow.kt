package com.ferrex.android.ui.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil.ImageLoader
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.detail.DetailImageState
import com.ferrex.android.core.detail.DetailRailItem
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.connections.*
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

@Composable
internal fun PhoneCreditRow(
    credits: DetailCredits, artwork: ConnectionArtwork, short: Boolean, page: LazyListState,
    portraits: LazyListState?, view: DetailRailItemPresentation?, server: String,
) {
    Column(Modifier.fillMaxWidth().creditBand(portraits, credits.portrait, inset = 12.dp, gap = 10.dp)
        .creditDrawer(credits)
        .padding(vertical = if (short) 8.dp else 14.dp).testTag("phone-credit-row")) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).semantics(mergeDescendants = true) {
                heading()
                if (credits.person != null) liveRegion = LiveRegionMode.Polite
            }) {
                val team = credits.matches?.team
                Text(if (team == null) credits.lead else "In common", color = Colors.Teal,
                    fontWeight = FontWeight.SemiBold, fontSize = 14.sp, lineHeight = 20.sp)
                if (team != null) Facts(team, primary = true, showScope = false)
                else Text(credits.title, color = Colors.Text, fontWeight = FontWeight.SemiBold,
                    fontSize = 20.sp, lineHeight = 26.sp)
            }
            if (credits.person != null) {
                IconButton(credits::clear, Modifier.size(48.dp).testTag("clear-credit")
                    .semantics { contentDescription = "Clear selected credit" }) {
                    Box(Modifier.size(34.dp).background(Colors.Text.copy(alpha = .07f), CircleShape)
                        .border(1.dp, Colors.Text.copy(alpha = .24f), CircleShape), contentAlignment = Alignment.Center) {
                        BrowseIcon("close", size = 18.dp, tint = Colors.Text)
                    }
                }
            }
        }
        val person = credits.profile
        val item = credits.selected
        if (person != null && item != null && view != null) {
            ConnectionAbout(credits.entry, false, item.title, person, { credits.current() && !credits.retiring }, credit = credits.credit) {
                PortraitImage(item, view, artwork.images, artwork.loader, server)
            }
        }
        Spacer(Modifier.height(if (short || person != null) 5.dp else 12.dp))
        when (credits.read) {
            DetailRead.Ready -> credits.matches?.let { matches ->
                key(credits, matches) { Films(credits, matches.films, artwork, short, page) }
            }
            DetailRead.Loading -> Row(Modifier.heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                CircularProgressIndicator(Modifier.size(20.dp), color = Colors.Teal, strokeWidth = 2.dp)
                Text("Finding other titles", color = Colors.Muted)
            }
            DetailRead.Empty -> Text("No other titles in your library.", color = Colors.Muted)
            DetailRead.Failed -> Column {
                Text("Couldn’t load these credits.", color = Colors.Muted)
                TextButton(credits::retry, Modifier.heightIn(min = 48.dp).testTag("retry-credit")) {
                    Text("Try again", color = Colors.Teal)
                }
            }
        }
    }
}

@Composable
private fun Films(credits: DetailCredits, films: List<DetailFilm>, artwork: ConnectionArtwork, short: Boolean, page: LazyListState) {
    val all = credits.matches?.all
    val saved = remember(credits, films) { credits.position(page.layoutInfo.viewportSize) }
    val state = rememberLazyListState(credits.startIndex - (saved?.distance ?: 0), saved?.offset ?: 0)
    fun open(index: Int) {
        val top = page.layoutInfo.visibleItemsInfo.firstOrNull { it.key == "detail-credits" }?.offset
        val first = state.firstVisibleItemIndex
        val position = if (top != null && first in 0..index) {
            DetailPosition(page.layoutInfo.viewportSize, top, films[first].id, index - first, state.firstVisibleItemScrollOffset)
        } else null
        credits.open(films[index], position)
    }
    val scale = LocalDensity.current.fontScale
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val space = maxWidth
        val one = films.singleOrNull()?.takeIf { all == null }
        if (short && space >= 492.dp && scale < 1.4f) {
            // A horizontal pairing keeps both the evidence and the timing
            // in the small amount of height left by the phone's chrome.
            val unit = ((space - 12.dp) / 2).coerceAtMost(350.dp)
            LazyRow(Modifier.fillMaxWidth().testTag("credit-films"), state,
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                itemsIndexed(films, key = { _, film -> film.key }) { index, film ->
                    Row(Modifier.width(if (one != null) space else unit).heightIn(min = if (all != null) 141.dp else 0.dp),
                        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                        DetailCover(film, credits, artwork, if (film.route.mediaType == BrowseMediaType.Episode) 128.dp else 94.dp, index, ::open)
                        Caption(film, Modifier.weight(1f).testTag("credit-caption-$index"), single = true) { open(index) }
                    }
                }
                if (all != null) item(key = "all") { SeeAllCredits(credits, all, 94.dp) }
            }
        } else if (all == null && films.size <= 2 && space >= 258.dp && scale < 1.4f) {
            Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                films.forEachIndexed { index, film ->
                    if (index != 0) HorizontalDivider(color = Colors.Muted.copy(alpha = .23f))
                    val leading = minOf(space * .31f, 116.dp)
                    val width = if (index == 0) leading else leading * .78f
                    Row(Modifier.fillMaxWidth().padding(start = (leading - width) / 2),
                        horizontalArrangement = Arrangement.spacedBy(14.dp), verticalAlignment = Alignment.CenterVertically) {
                        DetailCover(film, credits, artwork, width, index, ::open)
                        Caption(film, Modifier.weight(1f).testTag("credit-caption-$index"), single = true) { open(index) }
                    }
                }
            }
        } else {
            val width = when {
                scale >= 1.4f -> minOf(space * .8f, 214.dp)
                else -> minOf(space / 2.35f, 167.dp).coerceAtLeast(122.dp)
            }
            val align = all != null || films.any { it.route.mediaType != BrowseMediaType.Episode }
            LazyRow(Modifier.fillMaxWidth().testTag("credit-films"), state,
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                itemsIndexed(films, key = { _, film -> film.key }) { index, film ->
                    Column(Modifier.width(width), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        DetailCover(film, credits, artwork, width, index, ::open, posterSlot = align)
                        Caption(film, Modifier.fillMaxWidth(), single = false) { open(index) }
                    }
                }
                if (all != null) item(key = "all") { SeeAllCredits(credits, all, width) }
            }
        }
    }
}

@Composable
private fun SeeAllCredits(credits: DetailCredits, batch: CreditBatch, width: Dp) {
    val all = "See all credits for ${credits.title}"
    Column(Modifier.width(width).aspectRatio(2f / 3f).clip(MaterialTheme.shapes.small)
        .background(Colors.Text.copy(alpha = .08f)).testTag("credit-see-all")
        .semantics(mergeDescendants = true) { contentDescription = all }
        .clickable(role = Role.Button) { credits.seeAll(batch) },
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.Center) {
        BrowseIcon("forward", size = 32.dp, tint = Colors.Teal)
        Text("See all", color = Colors.Text, textAlign = TextAlign.Center, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
internal fun DetailCover(film: DetailFilm, credits: DetailCredits, artwork: ConnectionArtwork, width: Dp,
    index: Int, choose: (Int) -> Unit, tag: String = "credit-film", posterSlot: Boolean = false) {
    val still = film.route.mediaType == BrowseMediaType.Episode
    val save: (() -> Unit)? = if (!credits.canSave || still) null else ({ credits.save(film) })
    val requester = remember { FocusRequester() }
    val input = LocalInputModeManager.current
    val open = { choose(index) }
    PhonePoster(film.title, film, { credits.explore(film) }, open, save,
        shape = if (still && !posterSlot) PosterShape.Landscape else PosterShape.Portrait) { actions ->
        val cover = Modifier.width(width).testTag("$tag-$index")
            .focusRequester(requester).semantics(mergeDescendants = true) { contentDescription = film.label }
            .then(actions).clickable(role = Role.Button, onClickLabel = "Open details", onClick = open)
        if (posterSlot && still) CreditPosterSlot(film, artwork, cover)
        else DetailFilmPoster(film, artwork, cover)
    }
    LaunchedEffect(film) {
        if (credits.focusOnce(film) && input.inputMode == InputMode.Keyboard) requester.requestFocus()
    }
}

@Composable
private fun Caption(film: DetailFilm, modifier: Modifier, single: Boolean, open: () -> Unit) {
    Column(modifier.heightIn(min = 48.dp).clearAndSetSemantics { }.pointerInput(film) { detectTapGestures { open() } },
        verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(film.title, fontSize = if (single) 18.sp else 15.sp, lineHeight = if (single) 24.sp else 20.sp,
            fontWeight = FontWeight.SemiBold, color = Colors.Text,
            maxLines = if (single || LocalDensity.current.fontScale >= 1.4f) Int.MAX_VALUE else 3,
            overflow = TextOverflow.Ellipsis)
        if (film.timing.isNotEmpty()) Text(film.timing, color = Colors.Muted, fontSize = 13.sp, lineHeight = 18.sp)
        film.credit?.let { Text(it, color = Colors.Teal, fontSize = 13.sp, lineHeight = 18.sp) }
        if (single) Row(Modifier.padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("Details", color = Colors.Teal, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, lineHeight = 20.sp)
            BrowseIcon("forward", size = 16.dp, tint = Colors.Teal)
        }
    }
}

@Composable
private fun PortraitImage(item: DetailRailItem, view: DetailRailItemPresentation, images: Map<ImageRequestKey, ImageResolution>,
    loader: ImageLoader?, server: String, edge: Modifier = Modifier) {
    Box(Modifier.size(74.dp).then(edge).clip(CircleShape).background(Colors.Raised), contentAlignment = Alignment.Center) {
        val available = item.art.imageState is DetailImageState.Ready ||
            item.art.requestKey?.let { images[it] } is ImageResolution.Ready
        if (available && loader != null) {
            FerrexDetailMediaObject(item.art, view.media.copy(badges = emptyList(),
                sizing = DetailMediaSizing(74.dp, 74.dp, 74.dp, 1f)), images, loader, server,
                Modifier.fillMaxSize(), showPlaceholderText = false)
        } else Text(initials(item.title), color = Colors.Text.copy(alpha = .92f), fontSize = 22.sp,
            fontWeight = FontWeight.SemiBold, modifier = Modifier.clearAndSetSemantics { })
    }
}

@Composable
internal fun PhoneCreditPortrait(
    item: DetailRailItem, view: DetailRailItemPresentation, credits: DetailCredits?,
    at: DetailPortrait?, images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, server: String,
) {
    val part = item.subtitle?.takeIf(String::isNotBlank) ?: item.badge
    val active = at != null && credits?.choice == at
    val action = if (credits == null || at == null) Modifier else Modifier.clickable(role = Role.Button,
        onClickLabel = if (active) "Clear selected credit" else "Show credits and details for this person") {
        credits.toggle(at)
    }
    val large = LocalDensity.current.fontScale >= 1.4f
    Column(Modifier.width(if (large) 142.dp else 94.dp).testTag(view.testTag)
        .semantics(mergeDescendants = true) {
            contentDescription = listOfNotNull(item.title, part).joinToString(". ")
            selected = active
        }
        .then(action), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        PortraitImage(item, view, images, loader, server, Modifier.creditRim(active))
        Text(item.title, color = if (active) Colors.Teal else Colors.Text, fontWeight = FontWeight.SemiBold,
            fontSize = 13.sp, lineHeight = 17.sp, textAlign = TextAlign.Center,
            maxLines = if (large) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis)
        part?.let { Text(it, color = Colors.Muted, fontSize = 12.sp, lineHeight = 16.sp,
            maxLines = if (large) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center) }
    }
}
