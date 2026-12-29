package com.ferrex.android.ui

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.toArgb
import com.ferrex.android.ui.theme.ColorToken
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import com.ferrex.android.ui.theme.SampleLook
import java.io.File
import kotlin.math.abs
import org.junit.Assert.assertTrue

/** A page that a test has open. */
internal interface OpenPage : AutoCloseable {
    /** Lets everything on the page come to rest. */
    fun settle()

    /** What the screen shows now. */
    fun shot(): Bitmap
}

/** What the sample pages have for covers. */
internal enum class Covers {
    Real {
        override fun read(file: File): Bitmap = requireNotNull(BitmapFactory.decodeFile(file.path)) { file.absolutePath }
    },

    /** Without any color, so that every color on a page is the app's own. */
    Gray {
        override fun read(file: File): Bitmap =
            Bitmap.createBitmap(240, 360, Bitmap.Config.ARGB_8888).apply { eraseColor(0xFF707070.toInt()) }
    };

    abstract fun read(file: File): Bitmap
}

/**
 * Opens a page and changes the look under it. Everything on it has to follow at once, to the pixel as if the page had
 * been opened in that look, and the shipped look has to come back as it was. Nothing on it may have a color of its own,
 * except for the [inks] that tell kinds of things apart. Unless it has a ground of its own, it is [onPicture].
 * With FERREX_CHANNEL_CAPTURE_DIR set, the page is kept there in three looks beside each other.
 */
internal fun inEveryLook(name: String, inks: List<Int> = emptyList(), onPicture: Boolean = true, open: (Covers) -> OpenPage) {
    val wrong = mutableListOf<String>()
    fun same(case: String, expected: Bitmap, actual: Bitmap) {
        difference(expected, actual)?.let { wrong += "$case: $it" }
    }
    try {
        val followed = open(Covers.Gray).use { page ->
            fun wearing(colors: LookColors): Bitmap {
                Look.colors = colors
                page.settle()
                return page.shot()
            }
            val shipped = page.shot()
            val red = wearing(SampleLook.Red)
            strays(red, inks)?.let {
                wrong += "colors that do not come from the look: $it"
                keep("$name-red", listOf(red))
            }
            val followed = listOf(SampleLook.Violet, SampleLook.Warm).associateWith { wearing(it.colors) }
            same("back in the shipped look", shipped, wearing(LookColors.Shipped))
            if (onPicture) {
                Look.picture = Bitmap.createBitmap(3, 2, Bitmap.Config.ARGB_8888).apply { eraseColor(PINK) }.asImageBitmap()
                page.settle()
                val pink = page.shot()
                covered(pink)?.let {
                    wrong += "something covers the picture: $it"
                    keep("$name-pink", listOf(pink))
                }
                Look.picture = null
            }
            followed
        }
        for ((look, seen) in followed) {
            Look.colors = look.colors
            open(Covers.Gray).use { same("opened in $look", it.shot(), seen) }
        }
        Look.colors = LookColors.Shipped
        if (pictures != null) open(Covers.Real).use { page ->
            keep(name, SampleLook.entries.map { look ->
                Look.colors = look.colors
                Look.picture = look.picture
                page.settle()
                page.shot()
            })
        }
    } finally {
        Look.colors = LookColors.Shipped
        Look.picture = null
    }
    assertTrue(name + wrong.joinToString("") { "\n$it" }, wrong.isEmpty())
}

/** Where two pictures of a page differ, or null. */
private fun difference(expected: Bitmap, actual: Bitmap): String? {
    if (expected.sameAs(actual)) return null
    val before = expected.pixels()
    val after = actual.pixels()
    if (before.size != after.size) return "another size"
    val found = before.indices.filter { before[it] != after[it] }
    return "${area(found, expected.width)}, first %08X instead of %08X".format(after[found.first()], before[found.first()])
}

/**
 * What on a page in nothing but red has another color. Black, white and gray are none: they lie over films and covers.
 * Neither are the [inks], also where they mix with the page and with white letters.
 */
private fun strays(page: Bitmap, inks: List<Int>): String? {
    /** Whether so much of the ink, some white and nothing but red make this color. */
    fun mixed(color: Int, ink: Int, much: Float): Boolean {
        val green = Color.green(color) - much * Color.green(ink)
        val blue = Color.blue(color) - much * Color.blue(ink)
        val white = maxOf(0f, (green + blue) / 2)
        return abs(green - white) <= 2 && abs(blue - white) <= 2 && Color.red(color) >= much * Color.red(ink) + white - 4
    }
    val pixels = page.pixels()
    val strange = pixels.distinct().filter { color ->
        (abs(Color.green(color) - Color.blue(color)) > 4 || Color.green(color) > Color.red(color) + 4) &&
            inks.none { ink -> (0..100).any { mixed(color, ink, it / 100f) } }
    }.toSet()
    if (strange.isEmpty()) return null
    val found = pixels.indices.filter { pixels[it] in strange }
    return found.groupBy { pixels[it] }.entries.sortedByDescending { it.value.size }.take(8)
        .joinToString("; ") { (color, places) -> "%06X ".format(color and 0xFFFFFF) + area(places, page.width) }
}

/** No page has this color, in no look. */
private const val PINK = 0xFFFF00FF.toInt()

/** What is wrong with a page on a picture that is all [PINK]. One of its sides has to be free, and it has no plain parts. */
private fun covered(page: Bitmap): String? {
    val pixels = page.pixels()
    fun free(x: Int): Int {
        var longest = 0
        var here = 0
        for (y in 0 until page.height) {
            here = if (pixels[y * page.width + x] == PINK) here + 1 else 0
            longest = maxOf(longest, here)
        }
        return longest
    }
    val free = maxOf(free(0), free(page.width - 1))
    val canvas = LookColors.Shipped[ColorToken.BrowseCanvas].toArgb()
    val plain = pixels.indices.filter { pixels[it] == canvas }
    return when {
        free < page.height * 3 / 4 -> "it is seen along $free of ${page.height} pixels of a side"
        plain.size > pixels.size / 40 -> "the canvas is on ${area(plain, page.width)}"
        else -> null
    }
}

private fun Bitmap.pixels() = IntArray(width * height).also { getPixels(it, 0, width, 0, 0, width, height) }

private fun area(places: List<Int>, width: Int): String {
    val across = places.minOf { it % width }..places.maxOf { it % width }
    return "${places.size} pixels at $across, ${places.first() / width..places.last() / width}"
}

private val pictures = System.getenv("FERREX_CHANNEL_CAPTURE_DIR")?.let(::File)

/** Keeps pictures in the folder of FERREX_CHANNEL_CAPTURE_DIR, at half their size: upright ones beside each other, others in a column. */
internal fun keep(name: String, shots: List<Bitmap>) {
    val folder = pictures?.apply { mkdirs() } ?: return
    val width = shots.first().width / 2
    val height = shots.first().height / 2
    val upright = height > width
    val sheet = Bitmap.createBitmap(if (upright) width * shots.size else width, if (upright) height else height * shots.size,
        Bitmap.Config.ARGB_8888)
    val canvas = Canvas(sheet)
    shots.forEachIndexed { at, shot ->
        val left = if (upright) at * width else 0
        val top = if (upright) 0 else at * height
        canvas.drawBitmap(shot, null, Rect(left, top, left + width, top + height), Paint(Paint.FILTER_BITMAP_FLAG))
    }
    File(folder, "$name.png").outputStream().use { sheet.compress(Bitmap.CompressFormat.PNG, 100, it) }
}
