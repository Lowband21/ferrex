package com.ferrex.android.ui.home

import android.view.WindowManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider

/** Window manager owns the viewport; the editor alone consumes safe-drawing/IME insets. */
@Composable
internal fun PhoneBrowseEditorDialog(onDismissRequest: () -> Unit, content: @Composable () -> Unit) {
    // Compose 1.7.6's false-width path also replaces the incoming height constraint with
    // configuration.screenHeightDp and fixes the window to that child measurement. Keep
    // its normal measurement path and request a real full-window viewport instead.
    Dialog(onDismissRequest = onDismissRequest,
        properties = DialogProperties(usePlatformDefaultWidth = true, decorFitsSystemWindows = false)) {
        val window = (LocalView.current.parent as? DialogWindowProvider)?.window
        SideEffect {
            window?.setLayout(WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT)
        }
        content()
    }
}
