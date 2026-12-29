package com.ferrex.android.ui.theme

import androidx.compose.ui.graphics.Color
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LookColorsTest {
    @Test
    fun everyNameOfTheServerCounts() {
        for (look in listOf(SampleLook.Violet, SampleLook.Warm)) {
            assertEquals(ColorToken.entries.map { it.key }.toSet(), look.named.keys)
            for (token in ColorToken.entries) {
                val (red, green, blue, alpha) = look.named.getValue(token.key).drop(1).chunked(2).map { it.toInt(16) }
                assertEquals("$look ${token.key}", Color(red, green, blue, alpha), look.colors[token])
            }
        }
    }

    /** The server may know other names than the app, and may send anything under them. */
    @Test
    fun whatIsMissingUnknownOrUnreadableStaysAsShipped() {
        val colors = LookColors.of(mapOf(
            "color.accent" to "#b9a7e8FF",
            "color.of.tomorrow" to "#FFFFFFFF",
            "color.browse.canvas" to "100F19FF",
            "color.browse.text" to "#F2F2EB",
            "color.browse.muted" to "#BFBCC8FFF",
            "color.browse.card" to "#BFBCXXFF",
            "color.browse.panel" to "#-1234567",
            "color.browse.line" to "",
        ))
        assertEquals(Color(0xFFB9A7E8), colors[ColorToken.Accent])
        for (token in ColorToken.entries - ColorToken.Accent) assertEquals(token.key, token.shipped, colors[token])
    }

    @Test
    fun theSameValuesAreTheSameLook() {
        assertEquals(LookColors.Shipped, LookColors.of(emptyMap()))
        assertEquals(LookColors.of(SampleLook.Violet.named), SampleLook.Violet.colors)
        assertNotEquals(LookColors.Shipped, LookColors.of(mapOf("color.accent" to "#B9A7E8FF")))
    }

    /** A color written into a page stays when somebody chooses another look. */
    @Test
    fun noPageBringsColorsOfItsOwn() {
        val sources = listOf("src", "app/src", "mobile/android/app/src").map(::File).firstOrNull { File(it, "main/kotlin").isDirectory }
            ?: error("sources not found from ${File(".").absolutePath}")
        // These two tell kinds of channels apart.
        val apart = setOf("ChannelCover.kt", "ChannelStarter.kt")
        val own = Regex("""\bColor\((0[xX])?[0-9]|\bColor\.(Red|Green|Blue|Yellow|Cyan|Magenta|Gray|LightGray|DarkGray|parseColor)\b""")
        val found = listOf("main/kotlin", "tv/kotlin").flatMap { File(sources, it).walkTopDown() }
            .filter { it.extension == "kt" && it.name !in apart }
            .flatMap { file ->
                file.readLines().mapIndexedNotNull { index, line ->
                    "${file.name}:${index + 1}: ${line.trim()}".takeIf { own.containsMatchIn(line.substringBefore("//")) }
                }
            }
        assertTrue("Use a token:\n" + found.joinToString("\n"), found.isEmpty())
    }
}
