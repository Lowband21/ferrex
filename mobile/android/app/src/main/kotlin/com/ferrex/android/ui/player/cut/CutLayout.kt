package com.ferrex.android.ui.player.cut

import androidx.compose.ui.unit.IntRect
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** A place on the screen, in dp. */
internal data class CutBox(val left: Float, val top: Float, val width: Float, val height: Float) {
    val right get() = left + width
    val bottom get() = top + height

    fun pixels(density: Float) = IntRect((left * density).roundToInt(), (top * density).roundToInt(),
        (right * density).roundToInt(), (bottom * density).roundToInt())
}

/** What the edges of a screen take away, in dp: a camera, or the bars of the system. */
internal data class CutInsets(val left: Float, val top: Float, val right: Float, val bottom: Float) {
    companion object { val None = CutInsets(0f, 0f, 0f, 0f) }
}

/** A [layout] and where it lies on the screen. */
internal class CutPlan(val layout: CutLayout, val left: Float, val top: Float, val bottom: Float) {
    /** Where the surface of a held episode goes, on the whole screen. */
    val held: CutBox get() = layout.next.let { it.copy(left = it.left + left, top = it.top + top) }
}

/** The pictures meet in the middle of the screen, also where only one of its sides has a camera in it. */
internal fun cutPlan(width: Float, height: Float, aspect: Float, fontScale: Float, insets: CutInsets): CutPlan {
    val side = max(insets.left, insets.right)
    return CutPlan(CutLayout(width - 2 * side, height - insets.top - insets.bottom, aspect, fontScale), side, insets.top, insets.bottom)
}

/**
 * Where the two pictures of a cut go, and the words with them. Both are always whole: they share an edge in the middle of a
 * wide screen, and lie one above the other on a narrow one.
 *
 * All sizes are dp, and [fontScale] is how much larger the viewer reads. The held episode keeps its own video surface, so
 * the player and the screen over it take its place from the same numbers.
 */
internal class CutLayout(val width: Float, val height: Float, aspect: Float = 16f / 9, private val fontScale: Float = 1f) {
    /** The width of a picture for each part of its height. A very narrow or wide one gets bars, not all the room. */
    private val shape = aspect.coerceIn(1.2f, 2.4f)
    val stacked = width <= height
    private val flat = !stacked && height <= 440
    private val unit = min(width / 100, 1.85f * height / 100)

    val caption = when {
        stacked -> if (width <= 422) 15f else (width * .0355f).coerceIn(16f, 28f)
        flat -> if (height <= 330) 14f else 15f
        else -> (unit * 1.57f).coerceIn(16f, 55f)
    }
    val small = when {
        stacked -> if (width <= 422) 12f else (width * .0255f).coerceIn(12f, 24f)
        flat -> 12f
        else -> (unit * 1.16f).coerceIn(13f, 38f)
    }
    val space = when {
        stacked -> if (width <= 422) 9f else (width * .028f).coerceIn(9f, 21f)
        flat -> if (height <= 330) 8f else 10f
        else -> (unit * 1.85f).coerceIn(12f, 66f)
    }

    /** The number of an episode that nobody has seen yet. */
    val number = if (stacked) (width * .07f).coerceIn(22f, 70f) else (unit * 3.65f).coerceIn(22f, 138f)
    val title = (unit * 2.2f).coerceIn(20f, 80f)
    val label = (unit * 1.29f).coerceIn(14f, 45f)

    /** Two lines under a picture, as large as the viewer reads them. */
    val words = if (stacked) space * 2 + (caption * 1.25f + small * 1.55f) * fontScale
        else space + (caption * 1.30f + small * 1.6f) * fontScale

    /** Room for the ways out at the top. */
    val margin = if (stacked) width * .03f else if (flat) 14f else max(20f, unit * 3)
    val top = if (stacked) max(5f, height * .013f) else if (flat) 6f else max(14f, unit * 2.35f)
    private val head = top + max(TOUCH, label * (1.24f * fontScale + 1.4f))

    /** Both pictures have this size. */
    val pictureWidth: Float
    val pictureHeight: Float
    val past: CutBox
    val next: CutBox

    init {
        if (stacked) {
            val each = (height - head - top) / 2
            pictureWidth = min(width, max(each - words, 48f) * shape)
            pictureHeight = pictureWidth / shape
            val free = (height - head - 2 * (pictureHeight + words)).coerceAtLeast(0f) / 2
            past = CutBox((width - pictureWidth) / 2, head + free, pictureWidth, pictureHeight)
            next = past.copy(top = past.bottom + words)
        } else {
            val share = if (flat) .43f else if (width <= 1060) .448f else .461f
            val high = if (flat) .49f else if (width <= 1060) .48f else .51f
            // The words may grow, and then the pictures give way.
            val room = height - head - words - top
            pictureWidth = min(width * share, min(height * high, max(room, 48f)) * shape)
            pictureHeight = pictureWidth / shape
            val middle = height / 2 - pictureHeight / 2 - if (flat) 4f else words * .23f
            val upper = middle.coerceIn(head + 4f, max(head + 4f, height - top - words - pictureHeight))
            past = CutBox(width / 2 - pictureWidth, upper, pictureWidth, pictureHeight)
            next = past.copy(left = width / 2)
        }
    }

    /** What is left of the picture before this one, at the edge of the screen. Null where only an arrow fits. */
    val earlier: CutBox? = if (stacked) null else min(max(TOUCH, min(width * .08f, past.left - 2)), past.left - 2)
        .takeIf { it >= 24 }?.let { CutBox(past.left - 2 - it, past.top, it, pictureHeight) }

    /** One picture of a title with nothing after it, and the words below it. */
    val single: CutBox = run {
        val row = TOUCH * (if (stacked) 2.4f else 1f) * max(1f, fontScale * .8f) + space * 2
        val high = min(height * if (stacked) .54f else .63f, height - 2 * top - row - (if (flat) 0f else space * 2))
        val wide = min(width * if (stacked) .92f else .78f, max(high, 48f) * shape)
        CutBox((width - wide) / 2, max(top, (height - wide / shape - row) / 2), wide, wide / shape)
    }

    /**
     * How wide the title and the buttons below [single] are. They line up with the picture. Only a wide and flat screen has
     * too narrow a picture for them, and more than enough room beside it.
     */
    val singleRow = if (stacked) single.width else max(single.width, min(BUTTONS * max(1f, fontScale), width - 2 * margin))

    companion object {
        /** A title, the way through the pictures and Done beside each other. */
        const val BUTTONS = 520f

        /** Whoever taps needs this much. */
        const val TOUCH = 48f
    }
}
