package com.ferrex.android.ui.detail

import android.view.KeyEvent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailPageSession
import com.ferrex.android.core.detail.PlaceCursor
import com.ferrex.android.core.detail.findPlacePlan
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.player.storyFocus
import com.ferrex.android.ui.player.storyTime
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.delay

/** Merely opening Details never reads a still, subtitles or a history
 * anchor. A new visit does not inherit this modal or its images. */
@Composable
internal fun findMyPlace(
    host: StoryPlaceHost?,
    loaded: DetailLoadResult?,
    page: DetailPageModel?,
    owner: DetailPageSession,
    revision: ULong?,
    tv: Boolean,
): (() -> Unit)? {
    if (host == null || loaded == null || page == null || revision == null || page.emptyState != null ||
        loaded.route != page.route || !host.current()) return null
    val action = page.actions.firstOrNull {
        it.kind == DetailPageActionKind.Resume && it.playbackContract != null
    } ?: page.actions.firstOrNull {
        it.kind == DetailPageActionKind.Play && it.playbackContract != null
    } ?: return null
    val target = action.playbackContract ?: return null
    val plan = remember(loaded, action, page.detailFacts?.playback, page.watchState?.state) {
        page.findPlacePlan(loaded, action)
    } ?: return null
    val scope = rememberCoroutineScope()
    var visit by remember(host.identity, loaded, owner, revision, target) { mutableStateOf<StoryPlaceSession?>(null) }
    val session = visit
    if (session != null) FindPlaceDialog(session, tv)
    return {
        if (visit == null && host.current() && owner.activate(revision, action)) {
            visit = StoryPlaceSession(plan, host, scope, { owner.revision == revision }, { visit = null })
        }
    }
}

@Composable
private fun FindPlaceDialog(session: StoryPlaceSession, tv: Boolean) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val density = LocalDensity.current
    DisposableEffect(session, lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) session.close()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            session.dispose()
        }
    }
    LaunchedEffect(session) {
        session.begin()
        while (session.current()) delay(300)
        session.close()
    }
    // Wait for the picture itself. A network delay can slow the scan,
    // never make it jump several stills on the next animation frame.
    LaunchedEffect(session, session.showing, session.scanning, session.loading) {
        if (session.scanning && !session.loading) {
            delay(1_400)
            session.advance()
        }
    }
    Dialog(onDismissRequest = session::close,
        properties = DialogProperties(usePlatformDefaultWidth = false,
            dismissOnClickOutside = false, securePolicy = SecureFlagPolicy.SecureOn)) {
        CompositionLocalProvider(LocalDensity provides density) {
            PlaceScreen(session, tv)
        }
    }
}

@Composable
internal fun PlaceScreen(session: StoryPlaceSession, tv: Boolean) {
    val focused = LocalWindowInfo.current.isWindowFocused
    LaunchedEffect(session, focused) {
        if (!focused && session.scanning) session.toggleScan()
    }
    Column(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas).safeDrawingPadding().placeRemote(session, tv)
        .padding(horizontal = if (tv) 36.dp else 12.dp).testTag("place:screen")) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Find my place", Modifier.weight(1f), color = Color.White, style = MaterialTheme.typography.titleLarge,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            TextButton(session::close, Modifier.storyFocus(tv).testTag("place:cancel")) { Text("Cancel") }
        }
        BoxWithConstraints(Modifier.fillMaxSize()) {
            if (maxWidth > maxHeight && maxWidth >= 500.dp) {
                val panelWidth = (maxWidth * .32f).coerceIn(220.dp, 352.dp)
                Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                    PlaceStill(session, Modifier.weight(1f).fillMaxHeight().placeTouch(session, tv, focused))
                    PlaceControls(session, tv, Modifier.width(panelWidth))
                }
            } else {
                Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    PlaceStill(session, Modifier.fillMaxWidth().weight(.43f).placeTouch(session, tv, focused))
                    PlaceControls(session, tv, Modifier.weight(.57f))
                }
            }
        }
    }
}

@Composable
private fun PlaceStill(session: StoryPlaceSession, modifier: Modifier) {
    val frame = session.showing
    Box(modifier.background(Color.Black), contentAlignment = Alignment.Center) {
        if (frame != null) {
            val cursor = frame.cursor
            val ceiling = if (cursor.title == session.plan.titles.lastIndex)
                minOf(frame.row.duration, session.limit ?: frame.row.duration) else frame.row.duration
            val count = session.plan.titles.size
            val position = when {
                cursor.episodes -> "${cursor.title + 1} of $count"
                ceiling < frame.row.duration -> "${storyTime(frame.mark.at)}  ·  Resume ${storyTime(ceiling)}"
                else -> "${storyTime(frame.mark.at)} / ${storyTime(ceiling)}"
            }
            val label = listOfNotNull(frame.title.label, position).joinToString("  ·  ")
            Image(bitmap = frame.image, contentDescription = "Silent preview", contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize().testTag("place:still"))
            Text(label, Modifier.align(Alignment.TopStart).padding(8.dp)
                .background(ModernBrowseTheme.Canvas.copy(alpha = 0xCE / 255f), MaterialTheme.shapes.small).padding(horizontal = 10.dp, vertical = 5.dp),
                color = Color.White, style = MaterialTheme.typography.labelLarge)
            val progress = if (cursor.episodes) (cursor.title + 1) / count.toFloat()
                else frame.mark.at / ceiling.toFloat()
            val track = Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(3.dp)
            if (session.loading) LinearProgressIndicator(track)
            else Box(track.background(Color.White.copy(alpha = .20f))) {
                Box(Modifier.fillMaxHeight().fillMaxWidth(progress).background(ModernBrowseTheme.Progress))
            }
        } else if (session.loading) {
            CircularProgressIndicator(Modifier.size(32.dp).semantics { contentDescription = "Loading still" })
        }
    }
}

@Composable
private fun PlaceControls(session: StoryPlaceSession, tv: Boolean, modifier: Modifier) {
    val frame = session.showing
    val cursor = frame?.cursor
    val movie = frame?.title?.label == null
    val time = frame?.let { storyTime(it.mark.at) }
    val error = session.notice
    val first = remember(if (session.scanning) null else cursor, error, session.scanning) { FocusRequester() }
    val controls = Modifier.fillMaxWidth()
    val primary = controls.focusRequester(first).storyFocus(tv).testTag("place:primary")
    @Composable fun action() = controls.storyFocus(tv)
    val scroll = rememberScrollState()
    LaunchedEffect(first) { scroll.scrollTo(0) }
    RemoteDialogFocus(tv, first)
    Column(modifier.fillMaxWidth().verticalScroll(scroll).padding(vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        val heading = when {
            error != null -> "Preview unavailable"
            cursor == null -> "Finding your starting point…"
            session.starting -> "Checking your place…"
            cursor.backedUp -> "One moment earlier"
            cursor.confirm -> "Start here?"
            cursor.episodes -> "One still per episode"
            else -> "Recognize this moment?"
        }
        val explanation = when {
            error != null -> error
            cursor == null -> "Your saved place stays where it is."
            cursor.confirm -> "Play from $time. Cancel to keep your saved place."
            cursor.episodes && session.next == null -> "Last episode. Check this one or go back to the previous one."
            cursor.episodes && tv -> "Hold → to scan episodes. Release to check the previous one."
            cursor.episodes -> "Hold the picture to scan episodes. Release to check the previous one."
            session.scanning -> "Choose “This is new” to go back one moment."
            session.nextEpisode != null -> "Last preview in this episode. Continue if it looks familiar."
            session.next == null -> "Last preview. Go earlier or choose this moment."
            tv -> "Hold → to scan. Release at the first unfamiliar picture."
            else -> "Hold the picture to scan. Release at the first unfamiliar moment."
        }
        Text(heading, Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
            color = Color.White, style = MaterialTheme.typography.titleMedium)
        Text(explanation, Modifier.fillMaxWidth().padding(bottom = 6.dp),
            color = ModernBrowseTheme.Muted, style = MaterialTheme.typography.bodyMedium)
        when {
            error != null -> {
                if (session.canRetry) Button(session::retry, primary) { Text("Try again") }
                else Button(session::close, primary) { Text("Back to title") }
                if (cursor != null && session.canRetry) TextButton({ session.move(cursor) }, action()) { Text("Keep this picture") }
            }
            cursor == null -> OutlinedButton(session::close, primary) { Text("Back to title") }
            cursor.confirm -> {
                Button(session::play, primary, enabled = !session.starting) { Text("Play from here") }
                cursor.earlier()?.let { prior ->
                    OutlinedButton({ session.move(prior) }, action(), enabled = !session.loading) { Text("Earlier") }
                }
                TextButton({ session.move(PlaceCursor(cursor.title, cursor.mark)) }, action(), enabled = !session.loading) {
                    Text("Keep looking")
                }
            }
            else -> {
                val next = session.next
                val another = session.nextEpisode
                if (session.scanning || next == null && another == null) {
                    Button(session::stopAtNew, primary) { Text("This is new") }
                } else {
                    Button({ if (next != null) session.move(next) else if (another != null) session.move(another) },
                        primary, enabled = tv || !session.loading) {
                        Text(if (cursor.episodes || another != null) "Next episode" else "Next moment")
                    }
                    OutlinedButton(session::stopAtNew, action().testTag("place:lost")) { Text("This is new") }
                }
                if (session.scanning || next != null) {
                    TextButton(session::toggleScan, action(), enabled = session.scanning || !session.loading) {
                        Text(if (session.scanning) "Pause scan" else "Scan ahead")
                    }
                }
                if (!session.scanning) {
                    TextButton({
                        session.move(PlaceCursor(cursor.title, cursor.mark, confirm = !cursor.episodes))
                    }, action(), enabled = !session.loading) {
                        Text(if (cursor.episodes) "Check this episode" else "Start here")
                    }
                    cursor.earlier()?.let { prior ->
                        TextButton({ session.move(prior) }, action(), enabled = !session.loading) {
                            Text(if (cursor.mark == 0) "Previous episode" else "Earlier")
                        }
                    }
                    if (!cursor.episodes && cursor.mark > 0) {
                        TextButton({ session.move(PlaceCursor(cursor.title)) }, action(), enabled = !session.loading) {
                            Text(if (movie) "From the beginning" else "From episode start")
                        }
                    }
                    session.plan.adjacentSeason(cursor, forward = true)?.let { nextSeason ->
                        TextButton({ session.move(nextSeason) }, action().testTag("place:nextSeason"), enabled = !session.loading) {
                            Text("Next season")
                        }
                    }
                    val previousSeason = session.plan.adjacentSeason(cursor, forward = false)
                    if (previousSeason != null) {
                        TextButton({ session.move(previousSeason) }, action().testTag("place:previousSeason"), enabled = !session.loading) {
                            Text("Previous season")
                        }
                    }
                    if (session.plan.titles.size > 1 && (!cursor.episodes || cursor.title > 0) && previousSeason?.title != 0) {
                        TextButton({ session.move(PlaceCursor(0, episodes = true)) }, action(), enabled = !session.loading) {
                            Text("From the first episode")
                        }
                    }
                }
            }
        }
    }
}

/** Keep this on the stable picture surface. Replacing the Next button
 * during a long press must not lose the release. Buttons remain available
 * for one-handed use, keyboard navigation and touch exploration. */
private fun Modifier.placeTouch(session: StoryPlaceSession, tv: Boolean, focused: Boolean): Modifier {
    if (tv || !focused) return this
    return pointerInput(session) {
        var held = false
        var pressed: PlacePicture? = null
        fun browsing() = session.showing?.cursor?.confirm == false && session.notice == null && session.current()
        detectTapGestures(
            onPress = {
                held = false
                pressed = session.showing?.takeIf { browsing() && (!session.loading || session.scanning) }
                var released = false
                try {
                    released = tryAwaitRelease()
                } finally {
                    if (held) {
                        held = false
                        if (released && browsing()) session.stopAtNew()
                        else if (session.scanning) session.toggleScan()
                    }
                }
            },
            onLongPress = {
                if (pressed === session.showing && browsing() && !session.loading && session.next != null) {
                    held = true
                    if (!session.scanning) session.toggleScan()
                    session.advance()
                }
            },
            onTap = {
                if (pressed != null && browsing()) {
                    if (session.scanning) session.stopAtNew()
                    else if (pressed === session.showing) session.next?.let { next -> session.move(next) }
                }
            },
        )
    }
}

/** Hold Right on a remote, or tap it for a single step. The rest of the
 * remote moves through the ordinary vertical stack of labeled controls. */
@Composable
private fun Modifier.placeRemote(session: StoryPlaceSession, tv: Boolean): Modifier {
    if (!tv) return this
    var pressed by remember(session) { mutableStateOf(false) }
    var held by remember(session) { mutableStateOf(false) }
    val focused = LocalWindowInfo.current.isWindowFocused
    LaunchedEffect(pressed, focused) {
        if (!focused) {
            pressed = false
            held = false
        } else if (pressed) {
            delay(300)
            held = true
            if (!session.scanning) session.toggleScan()
            session.advance()
        }
    }
    return onPreviewKeyEvent { event ->
        val key = event.nativeKeyEvent
        if (key.keyCode != KeyEvent.KEYCODE_DPAD_RIGHT) return@onPreviewKeyEvent false
        if (key.action == KeyEvent.ACTION_UP && pressed) {
            pressed = false
            if (session.notice == null && session.showing?.cursor?.confirm == false) {
                if (key.isCanceled) {
                    if (held && session.scanning) session.toggleScan()
                } else if (held) session.stopAtNew() else session.next?.let { session.move(it) }
            }
            held = false
            return@onPreviewKeyEvent true
        }
        if (session.showing?.cursor?.confirm != false || session.notice != null) return@onPreviewKeyEvent false
        if (key.action == KeyEvent.ACTION_DOWN && key.repeatCount == 0 && !session.loading && session.next != null) {
            held = false
            pressed = true
        }
        true
    }
}
