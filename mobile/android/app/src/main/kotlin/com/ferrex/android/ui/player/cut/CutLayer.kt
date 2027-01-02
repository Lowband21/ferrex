@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.ui.player.cut

import android.graphics.Bitmap
import android.view.SurfaceView
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.absoluteOffset
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.media3.ui.PlayerView
import com.ferrex.android.core.playback.cut.CutEnding
import com.ferrex.android.core.playback.cut.CutReplay
import com.ferrex.android.core.playback.cut.CutStage
import com.ferrex.android.core.playback.cut.PlaybackCut
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.player.storyTime
import com.ferrex.android.ui.player.touchExploration
import com.ferrex.android.ui.theme.ModernBrowseTheme as T
import kotlinx.coroutines.delay

/** Both pictures move like this, and so does the player's own surface. */
internal const val CUT_MOVE_MS = 340
internal val CutEasing = CubicBezierEasing(.2f, .72f, .24f, 1f)

private const val PAIR_IDLE_MS = 14_000L
private const val REST_IDLE_MS = 8_500L

/** The one color in a dark room: the app's own for playing something, as bright as a thin line needs it. */
internal val CutTone: Color get() = T.PlayAction.let { tone ->
    val more = .91f / maxOf(tone.red, tone.green, tone.blue, .01f)
    if (more <= 1f) tone else Color(tone.red * more, tone.green * more, tone.blue * more)
}
private val Quiet: Color get() = T.Muted
private val Card: Color get() = T.Canvas

private fun words(size: Float, weight: Int = 450) = TextStyle(fontFamily = T.FontFamily, fontSize = size.sp, fontWeight = FontWeight(weight),
    letterSpacing = (-.02).em, lineHeight = 1.24.em)

/** The places that a remote can reach. */
private class CutFocus {
    val screen = FocusRequester()
    val past = FocusRequester()
    val next = FocusRequester()
    val done = FocusRequester()
    val stay = FocusRequester()
    val look = FocusRequester()
    val again = FocusRequester()

    /** Where it is now, as far as this screen moved it. */
    var on by mutableStateOf<FocusRequester?>(null)

    fun to(place: FocusRequester): Boolean {
        val moved = runCatching { place.requestFocus() }.isSuccess
        if (moved) on = place
        return moved
    }
}

/**
 * The screen of a [PlaybackCut], above the player. A held episode stays on the player's own surface: this leaves its place
 * open, and [CutLayout] tells both where that is.
 */
@Composable
internal fun CutLayer(cut: PlaybackCut, tv: Boolean, leave: () -> Unit, surfaceHeld: Boolean, insets: CutInsets = CutInsets.None) {
    val ending = cut.ending ?: return
    if (!cut.covers) return
    // The pictures and the surface of the held episode have their places on the screen, whichever way its words run.
    CompositionLocalProvider(LocalLayoutDirection provides LayoutDirection.Ltr) { CutScreen(cut, ending, tv, leave, surfaceHeld, insets) }
}

@Composable
private fun CutScreen(cut: PlaybackCut, ending: CutEnding, tv: Boolean, leave: () -> Unit, surfaceHeld: Boolean, insets: CutInsets) {
    val said = remember(ending) { CutWords(ending) }
    val focus = remember(ending) { CutFocus() }
    val replay = cut.replay
    val exploring = touchExploration()
    var touched by remember { mutableIntStateOf(0) }
    var asleep by remember { mutableStateOf(false) }
    val leaving by rememberUpdatedState(leave)

    fun back() { if (cut.replay != null) cut.endReplay() else leaving() }
    BackHandler(onBack = ::back)

    // Nobody touched the first choice: the room gets dark again. Whoever looks at a picture keeps it.
    val looks = if (tv) focus.on === focus.past else cut.towardsPast
    val sleeps = replay == null && !exploring && !looks && !cut.looking && (cut.stage == CutStage.Between || cut.stage == CutStage.Rest)
    val patience = LocalAccessibilityManager.current.let { manager ->
        val idle = if (cut.stage == CutStage.Rest) REST_IDLE_MS else PAIR_IDLE_MS
        maxOf(idle, manager?.calculateRecommendedTimeoutMillis(idle, containsIcons = true, containsText = true, containsControls = true) ?: idle)
    }
    LaunchedEffect(touched, sleeps, cut.stage, cut.visits) {
        asleep = false
        if (!sleeps) return@LaunchedEffect
        delay(patience)
        asleep = true
    }

    CutFocusEffect(cut, tv, focus)
    // An episode that opens by itself, and a moment that plays, need the screen as much as the film did.
    val view = LocalView.current
    val awake = cut.opens || replay != null && !replay.paused
    DisposableEffect(view, awake) {
        val before = view.keepScreenOn
        view.keepScreenOn = awake || before
        onDispose { view.keepScreenOn = before }
    }

    val keys = remember(cut) { CutKeys(cut, focus) { leaving() } }
    keys.focus = focus
    keys.asleep = asleep
    keys.wake = { touched++; asleep = false }
    keys.stacked = false
    val held = cut.stage == CutStage.Between && cut.heldAtMs != null && surfaceHeld && ending.moments.isNotEmpty() && replay == null

    BoxWithConstraints(Modifier.fillMaxSize()
        // Spoken as soon as it changes, and nowhere in the way of a finger that reads the screen.
        .semantics { paneTitle = announcement(cut, said) }
        .onPreviewKeyEvent { event -> keys.handle(event).also { if (event.type == KeyEventType.KeyDown) touched++ } }
        .pointerInput(Unit) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                touched++
                // This finger turns the light on, or is the second one of a double tap on what was here before. What lies
                // below it now was not to be seen.
                if (!asleep && !cut.unseen) return@awaitEachGesture
                asleep = false
                down.consume()
                do {
                    val event = awaitPointerEvent(PointerEventPass.Initial)
                    event.changes.forEach { it.consume() }
                } while (event.changes.any { it.pressed })
            }
        }
        .drawBehind { if (!held) drawRect(Color.Black) }
        .focusRequester(focus.screen).onFocusChanged { keys.onScreen = it.isFocused }.focusable()) {
        val density = LocalDensity.current
        val aspect = ending.moments.lastOrNull()?.picture?.let { it.width.toFloat() / it.height } ?: (16f / 9)
        val plan = cutPlan(maxWidth.value, maxHeight.value, aspect, density.fontScale, insets)
        keys.stacked = plan.layout.stacked
        Box(Modifier.absoluteOffset(plan.left.dp, plan.top.dp).size(plan.layout.width.dp, plan.layout.height.dp)) {
            when {
                cut.stage == CutStage.Black -> Box(Modifier.fillMaxSize().testTag("cut:black")
                    .clickable(interactionSource = null, indication = null, onClickLabel = "Show what to do next") { cut.wake() })
                ending.next != null && ending.moments.isNotEmpty() -> CutPair(cut, ending, said, plan.layout, tv, focus, held, leaving)
                cut.stage == CutStage.LookBack -> CutSingle(cut, said, plan.layout, tv, focus, leaving)
                ending.next != null -> CutText(cut, said, plan.layout, tv, focus, leaving)
                else -> CutRest(cut, ending, said, plan.layout, tv, focus, leaving)
            }
        }
        if (replay != null) key(replay) {
            CutReplayScreen(cut, replay, plan, maxWidth.value, maxHeight.value, tv)
        }
        val shade by animateFloatAsState(if (asleep) 1f else 0f, tween(if (asleep) 1_700 else 180), label = "shade")
        if (shade > 0f) Box(Modifier.fillMaxSize().drawBehind { drawRect(Color.Black.copy(alpha = shade)) })
    }
}

/** The first choice, or the picture on the left, whenever the cut says so. Touch keeps its own order. */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
private fun CutFocusEffect(cut: PlaybackCut, tv: Boolean, focus: CutFocus) {
    val input = LocalInputModeManager.current
    LaunchedEffect(cut.visits, cut.stage) {
        if (!tv && input.inputMode != InputMode.Keyboard) return@LaunchedEffect
        if (tv) input.requestInputMode(InputMode.Keyboard)
        withFrameNanos { }
        focus.to(when {
            cut.stage == CutStage.Black || cut.stage == CutStage.Opening -> focus.screen
            cut.towardsPast && cut.moment != null -> focus.past
            cut.stage == CutStage.Between -> focus.next
            else -> focus.done
        })
    }
}

/** What the remote does. Left always leads to what was, right and OK to what comes. */
private class CutKeys(private val cut: PlaybackCut, var focus: CutFocus, private val leave: () -> Unit) {
    var asleep = false
    var stacked = false
    var wake: () -> Unit = {}

    /** The focus is on none of the buttons. */
    var onScreen = false
    private val swallowed = mutableSetOf<Key>()
    private var backIsDown = false

    /** Where a press began. */
    private var pressed: FocusRequester? = null

    fun handle(event: KeyEvent): Boolean {
        val down = event.type == KeyEventType.KeyDown
        if (event.key == Key.Back || event.key == Key.Escape) {
            // Compose would spend the first press on the focus.
            if (down) backIsDown = true
            else if (backIsDown) {
                backIsDown = false
                if (cut.replay != null) cut.endReplay() else leave()
            }
            return true
        }
        // A button counts the release, and by then another one can be in the place of the one that was meant.
        if (!down) return swallowed.remove(event.key) || event.key.presses && focus.on !== pressed
        val first = event.nativeKeyEvent.repeatCount == 0
        // A key that is held can have gone down before this screen was here.
        if (!first && (event.key in swallowed || event.key.presses || event.key.moves)) return true
        if (event.key.presses) pressed = focus.on
        if ((event.key.presses || event.key.plays) && cut.unseen) {
            swallowed += event.key
            return true
        }
        val taken = press(event, first)
        // Whatever the press led to, letting go of the key does nothing there.
        if (taken) swallowed += event.key
        return taken
    }

    private fun press(event: KeyEvent, first: Boolean): Boolean {
        val key = event.key
        cut.replay?.let {
            return when {
                key.presses -> { cut.endReplay(); true }
                key == Key.Spacebar -> { it.toggle(); true }
                key.moves -> true
                else -> cut.mediaKey(event.nativeKeyEvent)
            }
        }
        val plays = key.plays
        if (asleep) {
            if (!key.moves && !key.presses && !plays && key != Key.Spacebar) return false
            wake()
            if (key == Key.DirectionLeft) toPast()
            return true
        }
        // Compose would enter the first picture with it.
        if (key.presses && onScreen && cut.stage != CutStage.Black) return true
        return when (cut.stage) {
            CutStage.Film -> false
            CutStage.Black -> when {
                key == Key.DirectionLeft -> { cut.wake(past = true); true }
                key == Key.MediaPause && cut.opens -> { cut.stay(); true }
                // An episode that comes by itself is only a moment away. Any other end can wait for a hand on the remote.
                key.moves || key.presses || plays -> { if (!cut.opens) cut.wake(); true }
                else -> false
            }
            CutStage.Opening -> when (key) {
                Key.DirectionLeft -> { cut.stay(past = true); true }
                Key.MediaPause -> { cut.stay(); true }
                Key.DirectionUp -> focus.to(focus.stay)
                Key.DirectionRight -> focus.to(focus.done)
                Key.DirectionDown -> focus.to(focus.screen)
                else -> false
            }
            CutStage.Rest -> when {
                plays -> { cut.playAgain(); true }
                key == Key.DirectionLeft -> {
                    if (focus.on === focus.again) focus.to(focus.done) else if (lost) focus.to(focus.look) else cut.lookBack()
                    true
                }
                key == Key.DirectionUp -> { if (lost || cut.moment != null) focus.to(focus.look); true }
                key == Key.DirectionRight -> { if (focus.on === focus.look || lost) focus.to(focus.done) else focus.to(focus.again); true }
                key == Key.DirectionDown -> focus.to(focus.done)
                else -> false
            }
            CutStage.LookBack -> when (key) {
                Key.DirectionLeft -> { if (focus.on === focus.past) cut.step(later = false) else focus.to(focus.past); true }
                Key.DirectionRight -> { if (focus.on !== focus.past || !cut.step(later = true)) focus.to(focus.done); true }
                Key.DirectionUp -> focus.to(focus.past)
                Key.DirectionDown -> focus.to(focus.done)
                else -> false
            }
            CutStage.Between -> between(key, plays, first)
        }
    }

    private fun between(key: Key, plays: Boolean, first: Boolean): Boolean {
        val pictures = cut.moment != null
        return when {
            plays -> { if (first) cut.goOn(); true }
            key == Key.DirectionLeft -> {
                if (focus.on === focus.past) cut.step(later = false) else if (pictures) toPast() else focus.to(focus.next)
                true
            }
            key == Key.DirectionRight -> {
                if (focus.on !== focus.past) focus.to(if (focus.on === focus.next && !pictures) focus.done else focus.next)
                else if (!cut.step(later = true)) focus.to(focus.next)
                true
            }
            key == Key.DirectionUp -> focus.to(if (stacked && pictures && focus.on === focus.next) focus.past else focus.done)
            key == Key.DirectionDown -> focus.to(if (stacked && pictures && focus.on === focus.done) focus.past else focus.next)
            key == Key.MoveHome && pictures -> focus.to(focus.past)
            key == Key.MoveEnd -> focus.to(focus.next)
            else -> false
        }
    }

    private val lost get() = cut.ending?.lost == true

    private fun toPast() { if (cut.stage == CutStage.Rest) cut.lookBack() else if (cut.moment != null) focus.to(focus.past) }

    private val Key.moves get() = this == Key.DirectionLeft || this == Key.DirectionRight || this == Key.DirectionUp || this == Key.DirectionDown
    private val Key.plays get() = this == Key.MediaPlay || this == Key.MediaPlayPause
    private val Key.presses get() = this == Key.DirectionCenter || this == Key.Enter || this == Key.NumPadEnter || this == Key.ButtonA
}

private fun Modifier.at(box: CutBox, height: Float = box.height) = absoluteOffset(box.left.dp, box.top.dp).size(box.width.dp, height.dp)

@Composable
private fun Picture(picture: Bitmap, modifier: Modifier, whole: Boolean = true, dim: Boolean = false) =
    Image(remember(picture) { picture.asImageBitmap() }, null, modifier, contentScale = if (whole) ContentScale.Fit else ContentScale.Crop,
        colorFilter = if (dim) Dimmed else null)

/** Like alpha, but it cuts nothing off: the light around a button lies outside of the words that fade in with it. */
private fun Modifier.fading(strength: Float) = graphicsLayer {
    alpha = strength
    compositingStrategy = CompositingStrategy.ModulateAlpha
}

/** Appears a little after the picture it belongs to. */
@Composable
private fun arrives(waitMs: Int, durationMs: Int = 280): Float {
    val shown = remember { Animatable(0f) }
    LaunchedEffect(Unit) { shown.animateTo(1f, tween(durationMs, waitMs)) }
    return shown.value
}

@Composable
private fun BoxScope.CutPair(cut: PlaybackCut, ending: CutEnding, said: CutWords, layout: CutLayout, tv: Boolean, focus: CutFocus,
    surfaceHeld: Boolean, leave: () -> Unit) {
    val moment = cut.moment ?: return
    val pictures = arrives(0, 320)
    val text = arrives(120)
    val opens = cut.stage == CutStage.Opening
    val heldAt = cut.heldAtMs

    // What was.
    CutTarget(layout.past, layout, tv, focus.past, said.describe(moment), "cut:past", cut::replayMoment) { lit ->
        key(moment) {
            Picture(moment.picture, Modifier.fillMaxWidth().height(layout.pictureHeight.dp).focusLine(lit, layout)
                .alpha(pictures * if (lit || !tv) 1f else .83f))
        }
        CutCaption("restart", said.replay(moment), said.seconds(moment), said.origin(moment, !layout.stacked || layout.width > 422), layout,
            lit || !tv, Modifier.alpha(text).padding(horizontal = if (layout.stacked) (CutLayout.TOUCH - layout.space).coerceAtLeast(0f).dp else 0.dp))
    }
    CutSteps(cut, ending, layout, tv, Modifier.alpha(pictures))

    // What comes.
    val numbered = !surfaceHeld || cut.heldDark
    val shown = if (heldAt != null) said.resume else said.play
    val below = if (heldAt != null) said.held(heldAt) else said.beforePlaying
    @Composable fun Next(lit: Boolean) = Box(Modifier.fillMaxWidth().height(layout.pictureHeight.dp).focusLine(lit, layout)
        .alpha(if (heldAt == null) pictures else 1f).then(if (numbered) Modifier.background(Card) else Modifier), contentAlignment = Alignment.Center) {
        if (numbered) Text(said.card, Modifier.clearAndSetSemantics { }.padding(horizontal = 12.dp), style = words(layout.number, 480), color = T.Text.copy(alpha = if (lit || !tv) 1f else .83f),
            textAlign = TextAlign.Center, maxLines = 2)
    }
    val inset = if (layout.stacked) (CutLayout.TOUCH - layout.space).coerceAtLeast(0f).dp else 0.dp
    if (opens) Column(Modifier.at(layout.next, layout.next.height + layout.words).testTag("cut:opening")
        .semantics(mergeDescendants = true) { contentDescription = "${said.card}. ${said.opening}" }) {
        Next(false)
        Row(Modifier.clearAndSetSemantics { }.padding(start = layout.space.dp + inset, top = layout.space.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy((layout.caption * .6f).dp)) {
            CircularProgressIndicator(Modifier.size(layout.caption.dp), color = T.Text, strokeWidth = 2.dp)
            Text(said.opening, style = words(layout.caption, 550), color = T.Text, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    } else CutTarget(layout.next, layout, tv, focus.next, "$shown. ${if (numbered) said.card + ". " else ""}$below", "cut:next", cut::goOn) { lit ->
        Next(lit)
        CutCaption("play", shown, null, below, layout, lit || !tv, Modifier.alpha(text).padding(horizontal = inset), always = true)
    }
    CutWaysOut(cut, layout, tv, focus, leave, Modifier.fading(text))
    // Beside the ways out.
    CutProblem(cut, layout, Modifier.align(Alignment.TopStart).padding(start = layout.margin.dp, top = layout.top.dp,
        end = (layout.margin + if (layout.stacked) 124 else 220).dp))
}

/** A picture and the words below it are one thing to press. */
@Composable
private fun CutTarget(box: CutBox, layout: CutLayout, tv: Boolean, focus: FocusRequester, description: String, tag: String, press: () -> Unit,
    content: @Composable (lit: Boolean) -> Unit) {
    val touches = remember { MutableInteractionSource() }
    val lit by touches.collectIsFocusedAsState()
    Column(Modifier.at(box, box.height + layout.words).focusRequester(focus).testTag(tag)
        .clickable(touches, indication = null, role = Role.Button, onClick = press)
        .semantics(mergeDescendants = true) { contentDescription = description }) { content(lit) }
}

/** The light along the lower edge says where OK goes. */
@Composable
private fun Modifier.focusLine(lit: Boolean, layout: CutLayout): Modifier {
    val strength by animateFloatAsState(if (lit) 1f else 0f, tween(160), label = "focus")
    val tone = CutTone
    return drawWithContent {
        drawContent()
        val high = maxOf(3.dp.toPx(), layout.pictureHeight.dp.toPx() * .011f)
        if (strength > 0f) drawRect(tone.copy(alpha = strength), Offset(0f, size.height - high), Size(size.width, high))
    }
}

@Composable
private fun CutCaption(icon: String, title: String, extra: String?, below: String, layout: CutLayout, lit: Boolean, modifier: Modifier,
    always: Boolean = false) {
    val color = if (lit) T.Text else Quiet
    Column(modifier.clearAndSetSemantics { }.padding(start = layout.space.dp, end = layout.space.dp, top = layout.space.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            BrowseIcon(icon, size = (layout.caption * 1.09f).dp, tint = if (lit || always) CutTone else Quiet)
            Text(title, Modifier.weight(1f, fill = false).padding(start = (layout.caption * .64f).dp), color = color, style = words(layout.caption, 550),
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (extra != null) Text(extra, Modifier.padding(start = (layout.caption * .64f).dp), color = Quiet, style = words(layout.caption * .85f), maxLines = 1)
        }
        Text(below, Modifier.padding(start = (layout.caption * 1.73f).dp, top = (layout.small * .3f).dp), color = Quiet, style = words(layout.small),
            maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** Further back, and forward again. A remote uses left and right on the picture itself. */
@Composable
private fun CutSteps(cut: PlaybackCut, ending: CutEnding, layout: CutLayout, tv: Boolean, modifier: Modifier) {
    val before = ending.moments.getOrNull(cut.chosen - 1)
    val edge = layout.earlier
    if (before != null && edge != null) Box(modifier.at(edge).focusProperties { canFocus = false }.testTag("cut:earlier")
        .clickable(role = Role.Button, onClickLabel = "Earlier moment") { cut.step(later = false) }
        .semantics { contentDescription = "Earlier moment" }, contentAlignment = Alignment.Center) {
        Picture(before.picture, Modifier.fillMaxSize(), whole = false, dim = true)
        BrowseIcon("previous", size = (layout.caption * 1.3f).dp)
    } else if (before != null && layout.stacked) CutStep("previous", "Earlier moment", "cut:earlier", modifier, layout,
        layout.past.left.coerceAtLeast(0f)) { cut.step(later = false) }
    if (!cut.hasLater) return
    if (layout.stacked) CutStep("next", "Later moment", "cut:later", modifier, layout,
        layout.past.right.coerceAtMost(layout.width) - CutLayout.TOUCH) { cut.step(later = true) }
    else Box(modifier.absoluteOffset((layout.past.right - CutLayout.TOUCH - layout.caption * .8f).dp,
        (layout.past.top + (layout.pictureHeight - CutLayout.TOUCH) / 2).dp).size(CutLayout.TOUCH.dp).clip(RoundedCornerShape(50))
        .background(T.Canvas.copy(alpha = .85f)).focusProperties { canFocus = false }.testTag("cut:later")
        .clickable(role = Role.Button, onClickLabel = "Later moment") { cut.step(later = true) }
        .semantics { contentDescription = "Later moment" }, contentAlignment = Alignment.Center) {
        BrowseIcon("next", size = (layout.caption * 1.1f).dp)
    }
}

@Composable
private fun CutStep(icon: String, label: String, tag: String, modifier: Modifier, layout: CutLayout, left: Float, press: () -> Unit) =
    Box(modifier.absoluteOffset(left.dp, (layout.past.bottom + ((layout.words - CutLayout.TOUCH) / 2).coerceAtLeast(0f)).dp).size(CutLayout.TOUCH.dp)
        .focusProperties { canFocus = false }.testTag(tag).clickable(role = Role.Button, onClickLabel = label, onClick = press)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) { BrowseIcon(icon, size = 20.dp) }

private val Dimmed = ColorFilter.colorMatrix(ColorMatrix().apply { setToScale(.44f, .44f, .44f, 1f) })

@Composable
private fun BoxScope.CutWaysOut(cut: PlaybackCut, layout: CutLayout, tv: Boolean, focus: CutFocus, leave: () -> Unit, modifier: Modifier = Modifier) {
    Row(modifier.align(Alignment.TopEnd).padding(top = layout.top.dp, end = layout.margin.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        if (cut.stage == CutStage.Opening) CutButton("Stay here", "pause", "cut:stay", layout, focus.stay, accent = true) { cut.stay() }
        CutButton("Done", "close", "cut:done", layout, focus.done, press = leave)
    }
}

@Composable
private fun CutButton(label: String, icon: String?, tag: String, layout: CutLayout, focus: FocusRequester, modifier: Modifier = Modifier,
    accent: Boolean = false, filled: Boolean = true, bright: Boolean = false,
    /** For whoever hears it, where [label] alone says too little. */
    described: String? = null, press: () -> Unit) {
    val touches = remember { MutableInteractionSource() }
    val lit by touches.collectIsFocusedAsState()
    val shape = RoundedCornerShape((layout.label * .72f).dp)
    val tone = CutTone
    val color = when {
        bright -> T.Canvas
        lit || filled -> T.Text
        else -> Quiet
    }
    Row(modifier.focusRequester(focus).testTag(tag).heightIn(min = CutLayout.TOUCH.dp)
        .drawBehind {
            if (!lit) return@drawBehind
            // Around the button and not on it, so the words keep their place.
            val gap = 4.dp.toPx()
            val line = 2.dp.toPx()
            val round = (layout.label * .72f).dp.toPx() + gap
            drawRoundRect(tone, Offset(-gap, -gap), Size(size.width + 2 * gap, size.height + 2 * gap),
                androidx.compose.ui.geometry.CornerRadius(round), style = androidx.compose.ui.graphics.drawscope.Stroke(line))
        }
        .clip(shape).background(if (bright) T.Text else if (filled) T.Raised else Color.Transparent)
        .clickable(touches, indication = null, role = Role.Button, onClick = press)
        .then(if (described == null) Modifier else Modifier.semantics { contentDescription = described })
        .padding(horizontal = (layout.label * 1.13f).dp, vertical = (layout.label * .7f).dp),
        horizontalArrangement = Arrangement.spacedBy((layout.label * .65f).dp), verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) BrowseIcon(icon, size = layout.label.dp, tint = if (bright) T.Canvas else if (accent) tone else color)
        Text(label, if (described == null) Modifier else Modifier.clearAndSetSemantics { }, style = words(layout.label, 500), color = color, maxLines = 1)
    }
}

@Composable
private fun CutProblem(cut: PlaybackCut, layout: CutLayout, modifier: Modifier) {
    val problem = cut.problem ?: return
    Text(problem, modifier.widthIn(max = 520.dp).heightIn(min = 24.dp).testTag("cut:problem"),
        style = words(layout.small), color = T.Text, maxLines = 3, overflow = TextOverflow.Ellipsis)
}

/** Without a picture that this screen has really shown, the names and the choices are enough. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BoxScope.CutText(cut: PlaybackCut, said: CutWords, layout: CutLayout, tv: Boolean, focus: CutFocus, leave: () -> Unit) {
    val heldAt = cut.heldAtMs
    Column(Modifier.align(Alignment.Center).widthIn(max = (layout.width * .82f).dp).fading(arrives(90, 430)),
        verticalArrangement = Arrangement.spacedBy((layout.title * .9f).dp)) {
        Column(Modifier.semantics(mergeDescendants = true) { }) {
            if (said.context.isNotEmpty()) Text(said.context, style = words(layout.label), color = Quiet)
            Text(said.title, style = words(layout.title * 1.2f, 500), color = T.Text, maxLines = 3, overflow = TextOverflow.Ellipsis)
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(14.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            if (cut.stage == CutStage.Opening) {
                Row(Modifier.heightIn(min = CutLayout.TOUCH.dp).testTag("cut:opening"),
                    horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(layout.label.dp), color = T.Text, strokeWidth = 2.dp)
                    Text(said.opening, style = words(layout.label, 500), color = T.Text)
                }
                CutButton("Stay here", "pause", "cut:stay", layout, focus.stay, accent = true) { cut.stay() }
            } else CutButton(if (heldAt == null) said.playNumber else "${said.resume} · ${storyTime(heldAt)}", "play", "cut:next", layout, focus.next,
                bright = true, press = cut::goOn)
            CutButton("Done", null, "cut:done", layout, focus.done, press = leave)
        }
        CutProblem(cut, layout, Modifier)
    }
}

/** The black after the last credit stays. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BoxScope.CutRest(cut: PlaybackCut, ending: CutEnding, said: CutWords, layout: CutLayout, tv: Boolean, focus: CutFocus, leave: () -> Unit) {
    Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().padding(horizontal = layout.margin.dp)
        .padding(bottom = (layout.height * if (layout.stacked) .11f else .115f).dp).fading(arrives(90, 1_150)),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy((layout.title * .75f).dp)) {
        Column(Modifier.semantics(mergeDescendants = true) { }, horizontalAlignment = Alignment.CenterHorizontally) {
            if (said.context.isNotEmpty()) Text(said.context, style = words(layout.label), color = Quiet, textAlign = TextAlign.Center)
            if (said.title.isNotEmpty()) Text(said.title, style = words(layout.title, 460), color = T.Text.copy(alpha = .92f),
                textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        val lookup = said.lookup(cut.looking)
        if (lookup.isNotEmpty()) Row(Modifier.testTag("cut:unknown").semantics(mergeDescendants = true) { },
            horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
            if (cut.looking) CircularProgressIndicator(Modifier.size(layout.label.dp), color = Quiet, strokeWidth = 2.dp)
            Text(lookup, style = words(layout.label), color = Quiet)
        }
        if (cut.stage == CutStage.Opening) FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterHorizontally),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(Modifier.heightIn(min = CutLayout.TOUCH.dp).testTag("cut:opening"),
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(layout.label.dp), color = T.Text, strokeWidth = 2.dp)
                Text(said.opening, style = words(layout.label, 480), color = T.Text)
            }
            CutButton("Stay here", "pause", "cut:stay", layout, focus.stay, accent = true) { cut.stay() }
            CutButton("Done", null, "cut:done", layout, focus.done, press = leave)
        } else FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterHorizontally), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // It stays while somebody checks: a second press on it leads nowhere else.
            if (ending.lost) CutButton("Retry", "refresh", "cut:retry", layout, focus.look, accent = true, filled = false) { cut.lookUp() }
            else if (ending.moments.isNotEmpty()) CutButton("Look back", "restart", "cut:look", layout, focus.look, accent = true, filled = false) { cut.lookBack() }
            CutButton("Done", "check", "cut:done", layout, focus.done, accent = true, press = leave)
            if (!ending.lost) CutButton("Play again", "play", "cut:again", layout, focus.again, accent = true, filled = false) { cut.playAgain() }
        }
        CutProblem(cut, layout, Modifier)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun BoxScope.CutSingle(cut: PlaybackCut, said: CutWords, layout: CutLayout, tv: Boolean, focus: CutFocus, leave: () -> Unit) {
    val moment = cut.moment ?: return
    val box = layout.single
    // The words and the buttons take what they need, and the picture gives way to them.
    Column(Modifier.absoluteOffset(((layout.width - layout.singleRow) / 2).dp, box.top.dp).width(layout.singleRow.dp)
        .height((layout.height - box.top - layout.top).dp), horizontalAlignment = Alignment.CenterHorizontally) {
        key(moment) {
            Picture(moment.picture, Modifier.weight(1f, fill = false).widthIn(max = box.width.dp).aspectRatio(box.width / box.height).alpha(arrives(0, 180)))
        }
        FlowRow(Modifier.fillMaxWidth().padding(top = layout.space.dp), horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(said.title, Modifier.weight(1f).align(Alignment.CenterVertically).widthIn(min = 140.dp), style = words(layout.title, 460), color = T.Text, maxLines = 2, overflow = TextOverflow.Ellipsis)
            // Not clipped: the light around the button in the middle lies outside of it.
            Row(Modifier.background(T.Raised, RoundedCornerShape((layout.label * .78f).dp)), verticalAlignment = Alignment.CenterVertically) {
                CutArrow("previous", "Earlier moment", "cut:earlier", cut.hasEarlier) { cut.step(later = false) }
                CutButton("Replay ${storyTime(moment.atMs)}", "restart", "cut:past", layout, focus.past, accent = true,
                    described = said.describe(moment), press = cut::replayMoment)
                CutArrow("next", "Later moment", "cut:later", cut.hasLater) { cut.step(later = true) }
            }
            CutButton("Done", "check", "cut:done", layout, focus.done, bright = true, press = leave)
        }
        CutProblem(cut, layout, Modifier.padding(top = 8.dp))
    }
}

@Composable
private fun CutArrow(icon: String, label: String, tag: String, enabled: Boolean, press: () -> Unit) =
    Box(Modifier.size(CutLayout.TOUCH.dp).focusProperties { canFocus = false }.testTag(tag)
        .clickable(enabled = enabled, role = Role.Button, onClickLabel = label, onClick = press)
        .semantics { contentDescription = label }, contentAlignment = Alignment.Center) {
        BrowseIcon(icon, size = 20.dp, tint = T.Text.copy(alpha = if (enabled) 1f else .35f))
    }

/**
 * A few seconds of what was, on a surface above the one of the held episode. The picture that it starts from grows to the
 * whole screen and stays until the first frame is there.
 */
@Composable
private fun CutReplayScreen(cut: PlaybackCut, replay: CutReplay, plan: CutPlan, width: Float, height: Float, tv: Boolean) {
    val picture = remember(replay) { cut.moment?.picture }
    val from = remember(replay) {
        val box = if (cut.stage == CutStage.LookBack) plan.layout.single else plan.layout.past
        box.copy(left = box.left + plan.left, top = box.top + plan.top)
    }
    val grown = remember(replay) { Animatable(0f) }
    LaunchedEffect(replay) { grown.animateTo(1f, tween(CUT_MOVE_MS, easing = CutEasing)) }
    var slow by remember(replay) { mutableStateOf(false) }
    LaunchedEffect(replay) {
        delay(800)
        slow = true
    }
    Box(Modifier.fillMaxSize().background(Color.Black).testTag("cut:replay")
        .clickable(interactionSource = null, indication = null, onClickLabel = if (replay.paused) "Play" else "Pause") { replay.toggle() }
        .semantics { contentDescription = "Replay" }) {
        val player = replay.player
        if (player != null) AndroidView(
            factory = { context ->
                PlayerView(context).apply {
                    useController = false
                    setBackgroundColor(android.graphics.Color.BLACK)
                    setShutterBackgroundColor(android.graphics.Color.BLACK)
                    // The held episode keeps its surface below.
                    (videoSurfaceView as? SurfaceView)?.setZOrderMediaOverlay(true)
                }
            },
            update = { it.player = player },
            onRelease = { it.player = null },
            modifier = Modifier.fillMaxSize(),
        )
        if (!replay.shown && picture != null) Picture(picture, Modifier
            .at(CutBox(from.left * (1 - grown.value), from.top * (1 - grown.value), from.width + (width - from.width) * grown.value,
                from.height + (height - from.height) * grown.value)))
        val layout = plan.layout
        if (!tv) CutButton("Back", "back", "cut:return", layout, remember { FocusRequester() },
            Modifier.absoluteOffset((plan.left + layout.margin).dp, (plan.top + layout.top).dp)) { cut.endReplay() }
        Row(Modifier.align(Alignment.BottomStart).padding(start = (plan.left + layout.margin).dp, bottom = (plan.bottom + layout.height * .055f).dp)
            .clip(RoundedCornerShape(8.dp)).background(T.Canvas.copy(alpha = .91f)).padding(horizontal = 14.dp, vertical = 10.dp).clearAndSetSemantics { },
            horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            if (!replay.shown && slow) CircularProgressIndicator(Modifier.size(layout.small.dp), color = T.Text, strokeWidth = 2.dp)
            else BrowseIcon(if (replay.paused) "pause" else "restart", size = layout.small.dp, tint = CutTone)
            Text("Replay", style = words(layout.small, 520), color = T.Text)
            Box(Modifier.width(96.dp).height(3.dp).background(T.Text.copy(alpha = .29f)).drawBehind {
                drawRect(Color.White, size = Size(size.width * replay.progress, size.height))
            })
        }
    }
}

/** What happened and what there is to do, for whoever does not see it. What went wrong comes first. */
private fun announcement(cut: PlaybackCut, said: CutWords): String = listOfNotNull(cut.problem, when {
    cut.replay != null -> "Replaying"
    cut.stage == CutStage.Black -> said.finished
    cut.stage == CutStage.Opening -> said.opening
    cut.stage == CutStage.LookBack -> cut.moment?.let(said::describe).orEmpty()
    cut.stage == CutStage.Rest -> listOf(said.finished, said.context, said.lookup(cut.looking)).filter { it.isNotEmpty() }.joinToString(" ")
    else -> cut.heldAtMs?.let { "${said.held(it)}. ${said.resume}" } ?: "${said.finished} ${said.play}"
}).joinToString(" ")
