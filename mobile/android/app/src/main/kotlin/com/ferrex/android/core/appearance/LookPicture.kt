package com.ferrex.android.core.appearance

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlin.math.ceil

/** The size of a screen in pixels, as it is held. One that [turns] is also held upright. */
internal class LookScreen(val width: Int, val height: Int, val turns: Boolean)

/**
 * Decodes the picture behind the pages, no larger than it is on [screen] when it fills it, and in full color:
 * with fewer bits its soft lights would show steps.
 * It lives only in the memory of the GPU where that is possible. [software] keeps it out of there for tests,
 * which draw without a GPU. Null when [bytes] are no picture.
 */
internal fun decodeLookPicture(bytes: ByteArray, screen: LookScreen, software: Boolean = false): ImageBitmap? {
    val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, size)
    if (size.outWidth !in 1..MOST_PIXELS || size.outHeight !in 1..MOST_PIXELS) return null
    val shown = lookPictureScale(size.outWidth, size.outHeight, screen)

    fun decoded(config: Bitmap.Config) = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply {
        inPreferredConfig = config
        if (shown < 1f) {
            inDensity = size.outWidth
            inTargetDensity = ceil(size.outWidth * shown).toInt()
        }
    })
    val bitmap = (if (software) null else decoded(Bitmap.Config.HARDWARE)) ?: decoded(Bitmap.Config.ARGB_8888)
    return bitmap?.asImageBitmap()
}

/** How much of its own size a picture has when it fills [screen], at most all of it. */
internal fun lookPictureScale(width: Int, height: Int, screen: LookScreen): Float {
    fun filling(across: Int, down: Int) = maxOf(across / width.toFloat(), down / height.toFloat())
    val held = filling(screen.width, screen.height)
    return minOf(1f, if (screen.turns) maxOf(held, filling(screen.height, screen.width)) else held)
}

/** The server's pictures are far below this. */
private const val MOST_PIXELS = 4096
