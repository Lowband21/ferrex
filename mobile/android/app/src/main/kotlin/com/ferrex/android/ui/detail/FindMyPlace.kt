package com.ferrex.android.ui.detail

import android.view.KeyEvent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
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
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.rememberTextMeasurer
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
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.player.storyFocus
import com.ferrex.android.ui.player.storyTime
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlin.math.roundToInt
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
        if (session.scanning && !session.loading && session.next != null) {
            delay(1_000)
            session.advance()
        }
    }
    Dialog(onDismissRequest = session::close,
        properties = DialogProperties(usePlatformDefaultWidth = false,
            dismissOnClickOutside = false, securePolicy = SecureFlagPolicy.SecureOn)) {
        CompositionLocalProvider(LocalDensity provides density) {
            // Nothing is revealed until the viewer is ready. Let the first
            // pictures arrive while they read, even on a slow connection.
            var welcome by remember(session) { mutableStateOf(true) }
            if (welcome) PlaceWelcome(session, tv) { welcome = false }
            else PlaceScreen(session, tv)
        }
    }
}

@Composable
internal fun PlaceWelcome(session: StoryPlaceSession, tv: Boolean, show: () -> Unit) {
    val episodes = session.plan.first.episodes
    val first = remember(session, session.notice) { FocusRequester() }
    RemoteDialogFocus(tv, first)
    Box(
        Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas).safeDrawingPadding()
            .testTag("place:welcome"),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            Modifier.widthIn(max = 500.dp).fillMaxWidth().verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                BrowseIcon("image", size = 26.dp, tint = ModernBrowseTheme.Teal)
                Text("Find my place", Modifier.semantics { heading() },
                    style = MaterialTheme.typography.headlineSmall, color = ModernBrowseTheme.Text)
            }
            Text(
                if (episodes) "Browse one silent picture per episode. Look inside the last one you remember."
                else "Use silent previews to find the last moment you remember.",
                style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Text,
            )
            val hold = if (tv) "Hold Right" else "Hold the picture"
            val step = if (episodes) "episode" else "moment"
            Text("$hold to scan. Let go at the first unfamiliar picture. We’ll go back one $step.",
                style = MaterialTheme.typography.bodyMedium, color = ModernBrowseTheme.Muted)
            Text("You may see something new. Only “Play from here” changes your saved place.",
                style = MaterialTheme.typography.bodyMedium, color = ModernBrowseTheme.Muted)
            val error = session.notice
            if (error != null) {
                Text(error, Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    style = MaterialTheme.typography.bodyMedium, color = ModernBrowseTheme.Text)
            }
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Button(
                    onClick = if (error == null) show else if (session.canRetry) session::retry else session::close,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).focusRequester(first)
                        .storyFocus(tv).testTag("place:primary"),
                ) {
                    Text(when {
                        error == null -> "Show previews"
                        session.canRetry -> "Try again"
                        else -> "Back to title"
                    })
                }
                TextButton(session::close, Modifier.fillMaxWidth().storyFocus(tv).testTag("place:cancel")) {
                    Text("Cancel")
                }
            }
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
            val compact = !tv && LocalDensity.current.fontScale > 1.2f && session.plan.titles.size > 1
            Text("Find my place", Modifier.weight(1f).semantics { heading() }, color = Color.White,
                style = if (compact) MaterialTheme.typography.titleMedium else MaterialTheme.typography.titleLarge,
                maxLines = 2, overflow = TextOverflow.Ellipsis)
            PlaceStarts(session, tv, compact)
            TextButton(session::close, Modifier.storyFocus(tv).testTag("place:cancel")) { Text("Cancel") }
        }
        BoxWithConstraints(Modifier.fillMaxSize()) {
            if (maxWidth > maxHeight && maxWidth >= 500.dp) {
                val panelWidth = (maxWidth * .32f).coerceIn(220.dp, 352.dp)
                Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                    PlaceStill(session, tv, Modifier.weight(1f).fillMaxHeight().placeTouch(session, tv, focused))
                    PlaceControls(session, tv, Modifier.width(panelWidth))
                }
            } else {
                // Center the picture and controls together on tall phones.
                // Keep their positions stable as status and button text change.
                val imageHeight = minOf(maxWidth * (9f / 16f), maxHeight * .43f)
                val controls = 296.dp * LocalDensity.current.fontScale.coerceAtLeast(1f)
                val room = (maxHeight - imageHeight - controls).coerceAtLeast(0.dp)
                Column(
                    Modifier.fillMaxSize().padding(top = room * .56f),
                    verticalArrangement = Arrangement.spacedBy(8.dp + minOf(room * .12f, 24.dp)),
                ) {
                    PlaceStill(session, tv, Modifier.fillMaxWidth().height(imageHeight).placeTouch(session, tv, focused))
                    PlaceControls(session, tv, Modifier.weight(1f))
                }
            }
        }
    }
}

@Composable
private fun PlaceStill(session: StoryPlaceSession, tv: Boolean, modifier: Modifier) {
    val frame = session.showing
    Box(modifier.background(Color.Black), contentAlignment = Alignment.Center) {
        if (frame != null) {
            val cursor = frame.cursor
            val ceiling = if (cursor.title == session.plan.titles.lastIndex)
                minOf(frame.row.duration, session.limit ?: frame.row.duration) else frame.row.duration
            val count = session.plan.titles.size
            val position = when {
                cursor.episodes && !tv -> null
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
            else if (tv || cursor.confirm) Box(track.background(Color.White.copy(alpha = .20f))) {
                Box(Modifier.fillMaxHeight().fillMaxWidth(progress).background(ModernBrowseTheme.Progress))
            }
        } else if (session.loading) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                CircularProgressIndicator(Modifier.size(28.dp))
            }
        }
    }
}

/** Keep jumps out of the path between a picture and its two decisions. */
@Composable
private fun PlaceStarts(session: StoryPlaceSession, tv: Boolean, compact: Boolean) {
    val frame = session.showing ?: return
    val cursor = frame.cursor
    if (session.notice != null || session.scanning || cursor.confirm) return
    val choices = buildList<Pair<String, PlaceCursor>> {
        session.resumeEpisode?.let { episode ->
            add("Start of $episode · Resume episode" to PlaceCursor(session.plan.titles.lastIndex))
        }
        if (!cursor.episodes && cursor.mark > 0 && tv) {
            add("From the beginning" to PlaceCursor(cursor.title))
        }
        session.plan.adjacentSeason(cursor, forward = true)?.let { add("Next season" to it) }
        session.plan.adjacentSeason(cursor, forward = false)?.let { add("Previous season" to it) }
        if (session.plan.titles.size > 1 && !cursor.episodes) {
            add("Browse episodes" to PlaceCursor(cursor.title, episodes = true))
        }
        if (session.plan.titles.size > 1 && cursor.title > 0 && none { it.second.title == 0 && it.second.episodes }) {
            add("From the first episode" to PlaceCursor(0, episodes = true))
        }
    }
    if (choices.isEmpty()) return
    var expanded by remember(session, cursor) { mutableStateOf(false) }
    Box {
        val trigger = Modifier.storyFocus(tv).testTag("place:jump")
        if (compact) {
            IconButton({ expanded = true }, trigger.semantics { contentDescription = "Change starting point" },
                enabled = !session.loading) { BrowseIcon("more") }
        } else {
            TextButton({ expanded = true }, trigger, enabled = !session.loading) { Text("Jump to…") }
        }
        DropdownMenu(expanded, { expanded = false }) {
            choices.forEach { (label, dest) ->
                DropdownMenuItem(text = { Text(label) }, onClick = {
                    expanded = false
                    session.move(dest)
                })
            }
        }
    }
}

/** Drag through the available marks, issuing only one request on release.
 * The visible picture and the playback action always refer to one mark. */
@Composable
private fun PlaceSeek(session: StoryPlaceSession, frame: PlacePicture) {
    val cursor = frame.cursor
    val last = if (cursor.episodes) session.plan.titles.lastIndex else frame.row.marks.lastIndex
    if (last < 1) return
    val selected = if (cursor.episodes) cursor.title else cursor.mark
    var scrubbing by remember(frame) { mutableStateOf<Int?>(null) }
    val index = scrubbing ?: selected
    val label = if (cursor.episodes) session.plan.titles[index].label.orEmpty()
        else storyTime(frame.row.marks[index].at)
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        val item = if (cursor.episodes) "Episode" else "Moment"
        val description = when {
            session.loading -> "Loading preview…"
            scrubbing != null -> "Jump to $label"
            else -> "$item ${selected + 1} of ${last + 1}"
        }
        // Keep the slider still under the thumb. A longer counter or a
        // new timestamp must not push it down a line at large text sizes.
        BoxWithConstraints(Modifier.weight(1f).padding(end = 4.dp)) {
            val style = MaterialTheme.typography.titleMedium
            val width = rememberTextMeasurer().measure(description, style, maxLines = 1).size.width
            val caption = when {
                width <= constraints.maxWidth -> description
                session.loading -> "Loading…"
                scrubbing != null -> label
                else -> "${selected + 1} / ${last + 1}"
            }
            Text(
                caption, Modifier.semantics {
                    liveRegion = LiveRegionMode.Polite
                    if (caption != description) contentDescription = description
                },
                maxLines = 1, color = ModernBrowseTheme.Text, style = style,
            )
        }
        TextButton(session::toggleScan, Modifier.testTag("place:scan"),
            enabled = session.scanning || session.next != null && !session.loading) {
            Text(session.scanLabel)
        }
    }
    Slider(
        value = index.toFloat(),
        onValueChange = { scrubbing = it.roundToInt().coerceIn(0, last) },
        onValueChangeFinished = {
            val to = scrubbing
            scrubbing = null
            if (to != null && to != selected && session.showing === frame) {
                session.move(if (cursor.episodes) PlaceCursor(to, episodes = true) else cursor.copy(mark = to))
            }
        },
        valueRange = 0f..last.toFloat(),
        steps = if (last <= 16) last - 1 else 0,
        enabled = !session.loading && !session.scanning,
        colors = SliderDefaults.colors(thumbColor = ModernBrowseTheme.Teal,
            activeTrackColor = ModernBrowseTheme.Progress, inactiveTrackColor = ModernBrowseTheme.Track,
            disabledActiveTrackColor = ModernBrowseTheme.Progress, disabledInactiveTrackColor = ModernBrowseTheme.Track),
        modifier = Modifier.fillMaxWidth().testTag("place:seek").semantics {
            contentDescription = if (cursor.episodes) "Browse episodes" else "Browse moments"
            stateDescription = label
        },
    )
}

private val StoryPlaceSession.scanLabel: String get() = when {
    !scanning -> "Scan ahead"
    next == null -> "Keep picture"
    else -> "Pause scan"
}

private fun StoryPlaceSession.scanHint(episodes: Boolean): String = when {
    next == null -> "Last picture. Keep it if it’s familiar, or choose “This is new” to go back."
    episodes -> "Choose “This is new” to look inside the previous episode."
    else -> "Choose “This is new” to review the previous moment."
}

/** Keep the step controls in the same spot, including at the last
 * picture. Finishing a run of taps can never start playback. */
@Composable
private fun PlaceBrowse(session: StoryPlaceSession, frame: PlacePicture) {
    val cursor = frame.cursor
    val prior = cursor.earlier()
    val next = session.next ?: session.nextEpisode
    val episode = cursor.episodes
    val inset = PaddingValues(horizontal = 8.dp, vertical = 10.dp)
    val ready = !session.loading
    PlaceSeek(session, frame)
    if (session.scanning) {
        Button(session::stopAtNew, Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("place:primary")) {
            Text("This is new")
        }
        Text(
            session.scanHint(episode),
            Modifier.fillMaxWidth().padding(top = 6.dp),
            color = ModernBrowseTheme.Muted, style = MaterialTheme.typography.bodyMedium,
        )
        return
    }
    if (next != null || prior != null) Row(
        Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        OutlinedButton({ prior?.let { session.move(it) } },
            Modifier.weight(1f).heightIn(min = 48.dp).testTag("place:earlier"),
            enabled = ready && prior != null, contentPadding = inset) {
            Text(if (cursor.mark == 0 && cursor.title > 0) "Prev. episode" else "Earlier")
        }
        Button({ next?.let { session.move(it) } },
            Modifier.weight(1.35f).heightIn(min = 48.dp).testTag("place:primary"),
            enabled = ready && next != null, contentPadding = inset) {
            Text(if (episode || session.nextEpisode != null) "Next episode" else "Next moment")
        }
    }
    OutlinedButton({
        session.move(PlaceCursor(cursor.title, cursor.mark, confirm = !episode))
    }, Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("place:choose"), enabled = ready) {
        Text(if (episode) "Look inside ${frame.title.label}" else "Choose this moment")
    }
    val hint = when {
        prior == null && next == null -> "Only the opening is available. Cancel to keep your saved place."
        episode && next == null -> "Last episode. Look inside the last one you remember."
        episode -> "Find the last episode you remember, then look inside it."
        session.startingHint != null -> session.startingHint.orEmpty()
        next == null -> "Last preview. Choose this moment or go earlier."
        session.nextEpisode != null -> "Last preview in this episode. Continue if it looks familiar."
        else -> "Tap the picture to advance. Hold to scan."
    }
    Text(hint, Modifier.fillMaxWidth().padding(top = 6.dp, bottom = 4.dp),
        style = MaterialTheme.typography.bodyMedium, color = ModernBrowseTheme.Muted)
}

@Composable
private fun PlaceControls(session: StoryPlaceSession, tv: Boolean, modifier: Modifier) {
    val frame = session.showing
    val cursor = frame?.cursor
    val time = frame?.let { storyTime(it.mark.at) }
    val error = session.notice
    val first = remember(if (session.scanning) null else cursor, error, session.scanning) { FocusRequester() }
    val controls = Modifier.fillMaxWidth()
    val primary = controls.heightIn(min = 48.dp).focusRequester(first).storyFocus(tv).testTag("place:primary")
    @Composable fun action() = controls.storyFocus(tv)
    val scroll = rememberScrollState()
    LaunchedEffect(first) { scroll.scrollTo(0) }
    RemoteDialogFocus(tv, first)
    Column(modifier.fillMaxWidth().verticalScroll(scroll).padding(vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (!tv && frame != null && !frame.cursor.confirm && error == null) {
            PlaceBrowse(session, frame)
            return@Column
        }
        val heading = when {
            error != null -> "Preview unavailable"
            cursor == null -> "Finding your starting point…"
            session.starting -> "Checking your place…"
            cursor.backedUp -> "One moment earlier"
            cursor.confirm -> "Start at $time?"
            session.scanning -> if (cursor.episodes) "Scanning episodes" else "Scanning moments"
            cursor.episodes -> "Which episode looks familiar?"
            else -> "Is this where you left off?"
        }
        val explanation = when {
            error != null -> error
            cursor == null -> "Your saved place stays where it is."
            cursor.confirm && cursor.backedUp -> "Play from $time or choose an earlier moment."
            cursor.confirm -> "Cancel to keep your saved place."
            session.scanning -> session.scanHint(cursor.episodes)
            cursor.episodes && session.next == null -> "Last episode. Look inside it or go back."
            cursor.episodes -> "Look inside the last episode you remember."
            session.startingHint != null -> session.startingHint.orEmpty()
            session.nextEpisode != null -> "Last preview in this episode. Continue if it looks familiar."
            session.next == null -> "Last preview. Go earlier or choose this moment."
            else -> "Hold Right to scan. Release to go back one picture."
        }
        Text(heading, Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
            color = Color.White, style = MaterialTheme.typography.titleMedium)
        if (tv || cursor?.confirm != true || error != null)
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
                Button(session::play, primary, enabled = !session.starting,
                    colors = ButtonDefaults.buttonColors(containerColor = ModernBrowseTheme.PlayAction,
                        contentColor = ModernBrowseTheme.OnPlayAction)) {
                    BrowseIcon("play", size = 18.dp, tint = ModernBrowseTheme.OnPlayAction)
                    Text("Play from here", Modifier.padding(start = 8.dp), style = MaterialTheme.typography.titleSmall)
                }
                if (!tv) {
                    Text(explanation, Modifier.fillMaxWidth().padding(vertical = 6.dp),
                        color = ModernBrowseTheme.Muted, style = MaterialTheme.typography.bodyMedium)
                }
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
                val last = next == null && another == null
                if (session.scanning) {
                    Button(session::stopAtNew, primary) { Text("This is new") }
                } else if (!last) {
                    Button({ if (next != null) session.move(next) else if (another != null) session.move(another) },
                        primary, enabled = tv || !session.loading) {
                        Text(if (cursor.episodes || another != null) "Next episode" else "Next moment")
                    }
                }
                if (session.scanning || next != null) {
                    TextButton(session::toggleScan, action(), enabled = session.scanning || !session.loading) {
                        Text(session.scanLabel)
                    }
                }
                if (!session.scanning) {
                    val choose = { session.move(PlaceCursor(cursor.title, cursor.mark, confirm = !cursor.episodes)) }
                    val label = if (cursor.episodes) "Look inside" else "Choose this moment"
                    if (last) Button(choose, primary) { Text(label) }
                    else TextButton(choose, action(), enabled = !session.loading) { Text(label) }
                    cursor.earlier()?.let { prior ->
                        TextButton({ session.move(prior) }, action(), enabled = !session.loading) {
                            Text(if (cursor.mark == 0) "Previous episode" else "Earlier")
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
