package com.ferrex.android.ui.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.connections.ConnectionArtwork
import com.ferrex.android.ui.connections.DetailCredits
import com.ferrex.android.ui.connections.DetailFilm
import com.ferrex.android.ui.connections.DetailPosition
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

@Composable
internal fun PhoneRelatedRow(credits: DetailCredits, artwork: ConnectionArtwork, page: LazyListState, short: Boolean) {
    val films = credits.related
    val saved = remember(credits, films) { credits.position(page.layoutInfo.viewportSize, forRelated = true) }
    val state = remember(credits, films) {
        // Revalidate saved IDs first. A rescan may change both the order and the count.
        LazyListState(credits.relatedIndex - (saved?.distance ?: 0), saved?.offset ?: 0)
    }
    fun position(index: Int): DetailPosition? {
        val top = page.layoutInfo.visibleItemsInfo.firstOrNull { it.key == "detail-related" }?.offset ?: return null
        val first = state.firstVisibleItemIndex.takeIf { it in 0..index } ?: return null
        return DetailPosition(page.layoutInfo.viewportSize, top, films[first].id, index - first, state.firstVisibleItemScrollOffset)
    }
    fun open(index: Int) = credits.open(films[index], position(index))
    fun follow(index: Int) = credits.follow(films[index], position(index))

    // Only request covers near the viewport. Provider lists can be much longer than credit previews.
    LaunchedEffect(credits, state) {
        snapshotFlow { state.firstVisibleItemIndex }.collect { first ->
            credits.showImages(films.drop((first - 1).coerceAtLeast(0)).take(8))
        }
    }
    DisposableEffect(credits) { onDispose { credits.showImages(emptyList()) } }

    val scale = LocalDensity.current.fontScale
    Column(Modifier.fillMaxWidth().testTag("phone-related"), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        HorizontalDivider(color = Colors.Muted.copy(alpha = .24f))
        Text("More like this", Modifier.semantics { heading() }, color = Colors.Text,
            fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold)
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            val space = maxWidth
            val gap = 12.dp
            val one = films.singleOrNull()
            if (one != null && scale < 1.4f && space >= 250.dp) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(15.dp)) {
                    DetailCover(one, credits, artwork, minOf(104.dp, space * .32f), 0, ::open, "related-film")
                    RelatedCaption(one, 0, Modifier.weight(1f), compact = true, ::open, ::follow)
                }
            } else {
                val sideBySide = short && space >= 536.dp && scale < 1.4f
                val preferred = if (scale >= 1.4f) minOf(212.dp, space * .82f) else 138.dp * scale.coerceAtLeast(1f)
                val count = ((space + gap) / (preferred + gap)).toInt().coerceIn(1, films.size)
                val hint = if (count == 1) .22f else .28f
                val width = when {
                    sideBySide -> (space + gap) / (if (films.size > 2) 2.18f else 2f) - gap
                    count == films.size -> minOf(preferred + 44.dp, (space + gap) / count - gap)
                    else -> minOf(preferred + 18.dp, (space + gap) / (count + hint) - gap)
                }
                LazyRow(Modifier.fillMaxWidth().testTag("related-films"), state,
                    horizontalArrangement = Arrangement.spacedBy(gap)) {
                    itemsIndexed(films, key = { _, film -> film.key }) { index, film ->
                        if (sideBySide) Row(Modifier.width(width), horizontalArrangement = Arrangement.spacedBy(gap)) {
                            DetailCover(film, credits, artwork, minOf(94.dp, width * .32f), index, ::open, "related-film")
                            RelatedCaption(film, index, Modifier.weight(1f), compact = false, ::open, ::follow)
                        } else Column(Modifier.width(width), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            DetailCover(film, credits, artwork, width, index, ::open, "related-film")
                            RelatedCaption(film, index, Modifier.fillMaxWidth(), compact = false, ::open, ::follow)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun RelatedCaption(film: DetailFilm, index: Int, modifier: Modifier, compact: Boolean,
    open: (Int) -> Unit, follow: (Int) -> Unit) {
    val large = LocalDensity.current.fontScale >= 1.4f
    val captionHeight = if (compact) 48.dp else with(LocalDensity.current) {
        // Reserve space below the title and year together, keeping the actions aligned.
        maxOf(48.dp, 20.sp.toDp() * 2 + 18.sp.toDp() + 3.dp)
    }
    val reasonLines = if (large) 4 else 3
    Column(modifier, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        // The poster already announces the title and the action to TalkBack.
        Column(Modifier.fillMaxWidth().heightIn(min = captionHeight).testTag("related-caption-$index")
            .clearAndSetSemantics { }.pointerInput(film) { detectTapGestures { open(index) } },
            verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(film.title, fontWeight = FontWeight.SemiBold, color = Colors.Text,
                fontSize = if (compact) 18.sp else 15.sp, lineHeight = if (compact) 24.sp else 20.sp,
                maxLines = if (compact) 3 else 2, overflow = TextOverflow.Ellipsis)
            Text(film.timing, color = Colors.Muted, fontSize = 13.sp, lineHeight = 18.sp,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        val reason = film.reason
        val action = if (reason == null) Modifier else Modifier.testTag("related-reason-$index")
            .semantics { contentDescription = reason.label }
            .clickable(role = Role.Button, onClickLabel = "Explore this connection with ${film.title}") { follow(index) }
        Box(Modifier.fillMaxWidth().heightIn(min = 48.dp).then(action)) {
            val label = reason?.let { if (compact) it.label else it.label.replace(" · ", "\n") }
            Text(if (label == null) "Suggested by TMDB" else "$label\u00a0›",
                if (label == null) Modifier else Modifier.clearAndSetSemantics { },
                fontSize = 14.sp, lineHeight = 19.sp, color = if (reason == null) Colors.Muted else Colors.Teal,
                fontWeight = if (reason == null) FontWeight.Normal else FontWeight.SemiBold,
                minLines = if (compact) 1 else reasonLines, maxLines = reasonLines, overflow = TextOverflow.Ellipsis)
        }
    }
}
