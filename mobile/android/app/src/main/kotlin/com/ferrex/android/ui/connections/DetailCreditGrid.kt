package com.ferrex.android.ui.connections

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.remoteFocusRing
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors
import com.ferrex.android.ui.theme.ModernBrowseTypography
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.launch

@Composable
internal fun DetailCreditGrid(credits: DetailCredits, artwork: ConnectionArtwork, tv: Boolean) {
    val model = credits.listing?.takeIf { it.current() } ?: return
    val close = { credits.closeGrid(model) }
    val density = LocalDensity.current
    key(model) {
        Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            // Match the drawer even though Dialog has its own display density.
            CompositionLocalProvider(LocalDensity provides density) {
                ModernBrowseTypography { CreditGridContent(credits, model, artwork, tv, close) }
            }
        }
    }
}

@Composable
private fun CreditGridContent(
    credits: DetailCredits,
    model: DetailCreditListing,
    artwork: ConnectionArtwork,
    tv: Boolean,
    close: () -> Unit,
) {
    Column(Modifier.fillMaxSize().background(Colors.Canvas).safeDrawingPadding()
        .padding(horizontal = if (tv) 38.dp else 18.dp)) {
        Row(Modifier.fillMaxWidth().padding(top = if (tv) 18.dp else 8.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).semantics(mergeDescendants = true) { heading() }) {
                Text("Credits in your library", fontSize = 14.sp, lineHeight = 19.sp, color = Colors.Teal)
                Text(model.title, fontWeight = FontWeight.Bold, fontSize = 22.sp, lineHeight = 28.sp,
                    color = Colors.Text, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            TextButton(close, Modifier.heightIn(min = 48.dp).testTag("close-credit-grid").remoteFocusRing(tv)) {
                Text("Done", color = Colors.Teal, fontWeight = FontWeight.SemiBold)
            }
        }
        BoxWithConstraints(Modifier.fillMaxWidth().weight(1f)) {
            CreditPosters(credits, model, artwork, tv, short = maxHeight < 330.dp)
        }
    }
}

@Composable
private fun CreditPosters(
    credits: DetailCredits,
    model: DetailCreditListing,
    art: ConnectionArtwork,
    tv: Boolean,
    short: Boolean,
) {
    val state = rememberLazyGridState()
    val scope = rememberCoroutineScope()
    val keyboard = tv || LocalInputModeManager.current.inputMode == InputMode.Keyboard
    var focus by remember { mutableStateOf<Int?>(null) }
    var restoring by remember { mutableStateOf(true) }
    var attempt by remember { mutableIntStateOf(0) }
    val large = LocalDensity.current.fontScale >= 1.4f
    val minimum = when {
        large -> 178.dp
        tv -> 128.dp
        short -> 112.dp
        else -> 132.dp
    }
    suspend fun reveal(index: Int) {
        if (index > 0) {
            withFrameNanos { }
            state.scrollToItem(index)
        }
        focus = index
    }
    LaunchedEffect(model, attempt) {
        // Load only as far as the old selection before normal scroll paging.
        // A failed return puts the retry action in view and keeps the target.
        val index = model.restore()
        if (!model.current()) return@LaunchedEffect
        reveal(index ?: model.films.size)
        if (index == null) return@LaunchedEffect
        restoring = false
        snapshotFlow {
            val last = state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
            model.next?.takeIf { !model.failed && last >= 0 && last + 4 >= model.films.size }
        }.collect { number -> if (number != null && model.next == number) model.more() }
    }
    LaunchedEffect(model, state) {
        snapshotFlow { state.layoutInfo.visibleItemsInfo.mapNotNull { model.films.getOrNull(it.index) } }
            .collect { credits.showGridImages(model, it) }
    }

    LazyVerticalGrid(GridCells.Adaptive(minimum), Modifier.fillMaxSize().testTag("credit-grid"), state,
        contentPadding = PaddingValues(top = 4.dp, bottom = 30.dp, start = 3.dp, end = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(if (tv) 18.dp else 14.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp)) {
        itemsIndexed(model.films, key = { _, film -> film.key }) { index, film ->
            val requester = remember { FocusRequester() }
            var focused by remember { mutableStateOf(false) }
            if (keyboard && focus == index) RemoteDialogFocus(true, requester)
            // A single large-type column should leave room for the credit
            // beneath the cover, even on a 320 dp phone.
            Column(Modifier.fillMaxWidth().wrapContentWidth().widthIn(max = 220.dp).fillMaxWidth()
                .testTag("grid-credit-$index").focusRequester(requester)
                .onFocusChanged {
                    focused = it.hasFocus
                    if (focused) focus = null
                }.semantics(mergeDescendants = true) { contentDescription = film.label }
                .clickable(role = Role.Button, onClickLabel = "Open details") { credits.openFromGrid(model, film) },
                verticalArrangement = Arrangement.spacedBy(2.dp)) {
                CreditPosterSlot(film, art, Modifier.fillMaxWidth(), focused)
                Spacer(Modifier.height(2.dp))
                Text(film.title, color = if (focused) Colors.Teal else Colors.Text, fontWeight = FontWeight.SemiBold,
                    fontSize = 15.sp, lineHeight = 19.sp, maxLines = if (large) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis)
                if (film.timing.isNotEmpty()) Text(film.timing, color = Colors.Muted, fontSize = 13.sp, lineHeight = 17.sp)
                film.credit?.let { Text(it, color = Colors.Teal, fontSize = 13.sp, lineHeight = 17.sp) }
            }
        }
        if (model.next != null) item(key = "more", span = { GridItemSpan(maxLineSpan) }) {
            Column(Modifier.fillMaxWidth().padding(vertical = 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                if (model.failed) {
                    Text("Couldn’t load more credits.", color = Colors.Muted)
                    val retry = remember { FocusRequester() }
                    if (keyboard && focus == model.films.size) RemoteDialogFocus(true, retry)
                    TextButton({
                        if (restoring) attempt++ else scope.launch {
                            val next = model.films.size
                            if (model.more() && model.films.size > next && keyboard) reveal(next)
                        }
                    }, Modifier.testTag("retry-grid").focusRequester(retry).remoteFocusRing(tv)) {
                        Text("Try again", color = Colors.Teal)
                    }
                } else {
                    CircularProgressIndicator(Modifier.size(24.dp).semantics { contentDescription = "Loading more" },
                        strokeWidth = 2.dp, color = Colors.Teal)
                }
            }
        }
    }
}

// Episodes keep the full still. The slot sets a common caption line in
// mixed rows, including the last cover next to See all.
@Composable
internal fun CreditPosterSlot(
    film: DetailFilm,
    art: ConnectionArtwork,
    modifier: Modifier,
    focused: Boolean = false,
) {
    val shape = RoundedCornerShape(6.dp)
    Box(modifier.aspectRatio(2f / 3f).clip(shape)
        .background(Colors.Text.copy(alpha = .06f))
        .then(if (focused) Modifier.border(2.dp, Colors.Teal, shape) else Modifier),
        contentAlignment = Alignment.Center) {
        DetailFilmPoster(film, art, Modifier.fillMaxWidth())
    }
}
