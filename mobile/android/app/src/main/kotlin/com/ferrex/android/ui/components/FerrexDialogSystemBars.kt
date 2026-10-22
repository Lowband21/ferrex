package com.ferrex.android.ui.components

import android.graphics.Color
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat

/** Ferrex is dark even when Android's system theme is light. Keep modal bars legible. */
@Composable
internal fun FerrexDialogSystemBars() {
    val window = (LocalView.current.parent as? DialogWindowProvider)?.window
    SideEffect {
        window?.let {
            WindowCompat.getInsetsController(it, it.decorView).apply {
                isAppearanceLightStatusBars = false
                isAppearanceLightNavigationBars = false
            }
            @Suppress("DEPRECATION")
            it.statusBarColor = Color.TRANSPARENT
            @Suppress("DEPRECATION")
            it.navigationBarColor = Color.TRANSPARENT
            if (Build.VERSION.SDK_INT >= 29) it.isNavigationBarContrastEnforced = false
        }
    }
}
