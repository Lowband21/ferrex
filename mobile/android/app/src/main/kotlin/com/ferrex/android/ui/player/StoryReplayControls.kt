package com.ferrex.android.ui.player

import android.view.KeyEvent
import android.view.accessibility.AccessibilityManager
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import com.ferrex.android.ui.components.RemoteDialogFocus
import kotlinx.coroutines.delay

private const val IDLE_MS = 3_000L

@Composable
internal fun touchExploration(): Boolean {
    val manager = LocalContext.current.getSystemService(AccessibilityManager::class.java)
    var active by remember(manager) { mutableStateOf(manager?.isTouchExplorationEnabled == true) }
    DisposableEffect(manager) {
        val listener = AccessibilityManager.TouchExplorationStateChangeListener { active = it }
        manager?.addTouchExplorationStateChangeListener(listener)
        onDispose { manager?.removeTouchExplorationStateChangeListener(listener) }
    }
    return active
}

/** The first tap or OK wakes a hidden player. The real buttons, including
 * End shared replay, only exist while the viewer can see them. */
@Composable
internal fun StoryReplayControls(
    tv: Boolean, autoHide: Boolean, first: FocusRequester, mediaKey: (KeyEvent) -> Boolean,
    quietStart: Boolean = false,
    content: @Composable BoxScope.(visible: Boolean) -> Unit,
) {
    val picture = remember { FocusRequester() }
    val waking = remember { mutableSetOf<Int>() }
    var interaction by remember { mutableIntStateOf(0) }
    var shown by remember { mutableStateOf(!quietStart) }
    val pinned = touchExploration() || !autoHide
    val visible = pinned || shown
    val timeout = LocalAccessibilityManager.current?.calculateRecommendedTimeoutMillis(
        IDLE_MS, containsIcons = true, containsText = true, containsControls = true,
    )?.coerceAtLeast(IDLE_MS) ?: IDLE_MS
    LaunchedEffect(pinned, interaction, timeout) {
        if (!pinned) {
            delay(timeout)
            shown = false
        } else if (!quietStart || interaction > 0) shown = true
    }
    RemoteDialogFocus(tv, if (visible) first else picture)
    Box(Modifier.fillMaxSize().background(Color.Black)
        .pointerInput(Unit) {
            awaitEachGesture {
                // Observe button taps without consuming their clicks.
                awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                interaction++
            }
        }
        .onPreviewKeyEvent { event ->
            val key = event.nativeKeyEvent
            val code = key.keyCode
            if (key.action == KeyEvent.ACTION_UP && waking.remove(code)) return@onPreviewKeyEvent true
            val media = mediaKey(key)
            if (key.action != KeyEvent.ACTION_DOWN) return@onPreviewKeyEvent media
            val navigation = when (code) {
                KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER,
                KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_DPAD_UP,
                KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT -> true
                else -> false
            }
            if (!media && !navigation) return@onPreviewKeyEvent false
            interaction++
            shown = true
            // Focus can move before key-up. Consume repeats and the release
            // of the waking press even when they reach a new button.
            if (key.repeatCount == 0) waking.remove(code)
            if (!visible && navigation) waking.add(code)
            media || code in waking
        }) {
        content(visible)
        if (!visible) {
            Box(Modifier.fillMaxSize().focusRequester(picture).testTag("story:show-controls")
                .clickable(interactionSource = null, indication = null, onClickLabel = "Show replay controls") {
                    shown = true
                    interaction++
                })
        }
    }
}
