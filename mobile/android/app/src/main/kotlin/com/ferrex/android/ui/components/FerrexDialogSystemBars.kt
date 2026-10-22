package com.ferrex.android.ui.components

import android.graphics.Color
import android.os.Build
import android.view.View
import android.view.ViewTreeObserver
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat

/** Ferrex is dark even when Android's system theme is light. Keep modal bars legible. */
@Composable
internal fun FerrexDialogSystemBars() {
    val view = LocalView.current
    DisposableEffect(view) {
        val apply = Runnable {
            val window = generateSequence(view) { it.parent as? View }
                .filterIsInstance<DialogWindowProvider>().firstOrNull()?.window
            window?.let {
                @Suppress("DEPRECATION")
                it.statusBarColor = Color.TRANSPARENT
                @Suppress("DEPRECATION")
                it.navigationBarColor = Color.TRANSPARENT
                if (Build.VERSION.SDK_INT >= 29) it.isNavigationBarContrastEnforced = false
                WindowCompat.getInsetsController(it, it.decorView).apply {
                    isAppearanceLightStatusBars = false
                    isAppearanceLightNavigationBars = false
                }
            }
        }
        // Composition may precede Dialog.show(). Apply against its attached window,
        // after Material/platform focus setup, rather than relying on that early value.
        val attachment = object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(v: View) { v.post(apply) }
            override fun onViewDetachedFromWindow(v: View) { v.removeCallbacks(apply) }
        }
        val observer = view.viewTreeObserver
        val focus = ViewTreeObserver.OnWindowFocusChangeListener { focused ->
            if (focused) view.post(apply)
        }
        view.addOnAttachStateChangeListener(attachment)
        observer.addOnWindowFocusChangeListener(focus)
        if (view.isAttachedToWindow) view.post(apply)
        onDispose {
            view.removeCallbacks(apply)
            view.removeOnAttachStateChangeListener(attachment)
            if (observer.isAlive) observer.removeOnWindowFocusChangeListener(focus)
            else view.viewTreeObserver.removeOnWindowFocusChangeListener(focus)
        }
    }
}
