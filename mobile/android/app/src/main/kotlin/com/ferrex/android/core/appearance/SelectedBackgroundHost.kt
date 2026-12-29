package com.ferrex.android.core.appearance

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.toSize
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlin.math.roundToInt

/** Whether the page is on the picture of a [SelectedBackgroundHost] and leaves its own background out. */
internal val LocalSelectedBackground = staticCompositionLocalOf { false }

/** What a page paints behind itself: the canvas, but nothing on the picture. */
@Composable
internal fun pageGround(): Color = if (LocalSelectedBackground.current) Color.Transparent else ModernBrowseTheme.Canvas

/** Puts the picture of the [Look] behind a page that is [enabled] for it. */
@Composable
internal fun SelectedBackgroundHost(
    enabled: Boolean,
    modifier: Modifier = Modifier,
    content: @Composable BoxScope.() -> Unit,
) {
    Box(modifier.fillMaxSize().then(if (enabled) Modifier.selectedBackground() else Modifier)) {
        CompositionLocalProvider(LocalSelectedBackground provides enabled) { content() }
    }
}

/** A whole page on the picture, or on the background of the theme while there is none. */
@Composable
internal fun SelectedBackgroundPage(content: @Composable () -> Unit) {
    val theme = MaterialTheme.colorScheme
    SelectedBackgroundHost(enabled = true) {
        Surface(Modifier.fillMaxSize(), color = if (Look.picture == null) theme.background else Color.Transparent,
            contentColor = theme.onBackground, content = content)
    }
}

/**
 * Draws the picture of the [Look] behind the content, or the canvas while there is none. The picture fills the window
 * and not the content, so it stays where it is when that scrolls, shrinks or moves.
 */
@Composable
internal fun Modifier.selectedBackground(): Modifier {
    // The window as the content sees it.
    var window by remember { mutableStateOf(Rect.Zero) }
    return onGloballyPositioned { content ->
        val root = content.findRootCoordinates()
        window = Rect(content.localPositionOf(root, Offset.Zero), root.size.toSize())
    }.drawBehind { drawLook(window) }
}

private fun DrawScope.drawLook(window: Rect) {
    val picture = Look.picture ?: return drawRect(ModernBrowseTheme.Canvas)
    val scale = maxOf(window.width / picture.width, window.height / picture.height)
    val size = IntSize((picture.width * scale).roundToInt(), (picture.height * scale).roundToInt())
    val corner = IntOffset(
        (window.center.x - size.width / 2f).roundToInt(),
        (window.center.y - size.height / 2f).roundToInt(),
    )
    clipRect { drawImage(picture, dstOffset = corner, dstSize = size) }
}
