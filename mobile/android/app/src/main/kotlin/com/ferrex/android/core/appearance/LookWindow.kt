package com.ferrex.android.core.appearance

import android.app.Activity
import android.graphics.drawable.ColorDrawable
import android.os.SystemClock
import android.view.View
import android.view.ViewTreeObserver
import android.view.Window
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.graphics.toArgb
import com.ferrex.android.ui.theme.FerrexDesignTokens

/** Holds back the first frame until the kept picture is there, so that nobody sees the pages change. Never for long. */
internal fun Activity.awaitLook(look: LookKeeper) {
    val content = findViewById<View>(android.R.id.content)
    val latest = SystemClock.uptimeMillis() + LONGEST_WAIT
    content.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
        override fun onPreDraw(): Boolean {
            if (!look.ready && SystemClock.uptimeMillis() < latest) return false
            content.viewTreeObserver.removeOnPreDrawListener(this)
            return true
        }
    })
}

/** The window itself shows for moments where no page is drawn yet. */
@Composable
internal fun WindowInLook(window: Window) {
    val ground = FerrexDesignTokens.Palette.SlateCanvas
    LaunchedEffect(window, ground) { window.setBackgroundDrawable(ColorDrawable(ground.toArgb())) }
}

private const val LONGEST_WAIT = 500L
