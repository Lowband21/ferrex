package com.ferrex.android.ui.admin

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue

/** An editor may resume through reflow, but leaving its route ends that editing session. */
internal class AccountEditorFocusState(
    private val routeIsCurrent: () -> Boolean,
    restoredField: String? = null,
) {
    private var lastFocusedField by mutableStateOf(restoredField)
    val activeField: String? get() = lastFocusedField.takeIf { !disposed && routeIsCurrent() }
    var restoreField by mutableStateOf(restoredField); private set
    private var generation = 0L
    private var disposed = false

    fun beginRestoration(): Long {
        generation++
        restoreField = activeField
        return generation
    }

    private fun accepts(candidate: Long) = !disposed && routeIsCurrent() && candidate == generation

    fun shouldRestore(candidate: Long, field: String) = accepts(candidate) && restoreField == field

    fun ownsFocus(candidate: Long, field: String) = accepts(candidate) && lastFocusedField == field

    fun focusChanged(candidate: Long, field: String, focused: Boolean): Boolean {
        if (!accepts(candidate)) return false
        // Initial/retiring blur callbacks must not cancel a pending replacement
        // widget's restoration. Hiding the IME does not end editing either.
        if (focused) {
            lastFocusedField = field
            restoreField = null
        }
        return true
    }

    // The route holder saves its outgoing registry after model.route changes.
    // Keep text/selection/scroll, but do not revive the old editor on Back.
    fun savedField(): String? = lastFocusedField.takeIf { routeIsCurrent() }

    fun dispose() {
        disposed = true
        generation++
        // Leave the last field available to an Activity recreation's saver. The
        // current-route predicate decides whether it belongs in that payload.
    }
}

/** Keep this within AccountRouteState's existing authenticated route provider. */
@Composable
internal fun rememberAccountEditorFocusState(routeIsCurrent: () -> Boolean): AccountEditorFocusState {
    val saver = remember(routeIsCurrent) {
        Saver<AccountEditorFocusState, String>(
            save = { it.savedField() },
            restore = { AccountEditorFocusState(routeIsCurrent, it) },
        )
    }
    val state = rememberSaveable(saver = saver) { AccountEditorFocusState(routeIsCurrent) }
    DisposableEffect(state) { onDispose { state.dispose() } }
    return state
}
