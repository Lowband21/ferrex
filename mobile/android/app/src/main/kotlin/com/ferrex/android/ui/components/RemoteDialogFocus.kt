package com.ferrex.android.ui.components

import androidx.compose.foundation.border
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.dp

/** A dialog has its own input mode, even if the guide was using the D-pad. */
@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
@Composable
internal fun RemoteDialogFocus(remote: Boolean, requester: FocusRequester, ready: Boolean = true) {
    if (!remote) return
    val input = LocalInputModeManager.current
    val focused = LocalWindowInfo.current.isWindowFocused
    val canFocus by rememberUpdatedState(ready)
    LaunchedEffect(requester, focused) {
        if (focused) {
            input.requestInputMode(InputMode.Keyboard)
            withFrameNanos { }
            if (canFocus) requester.requestFocus()
        }
    }
}

/** Keep the directional focus ring independent of selection. */
@Composable
internal fun Modifier.remoteFocusRing(remote: Boolean): Modifier {
    if (!remote) return this
    var focused by remember { mutableStateOf(false) }
    val tracked = onFocusChanged { focused = it.hasFocus }
    return if (focused) tracked.border(3.dp, MaterialTheme.colorScheme.onSurface,
        MaterialTheme.shapes.small) else tracked
}
