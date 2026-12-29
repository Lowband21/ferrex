package com.ferrex.android.core.appearance

import com.ferrex.android.ui.theme.SampleLook
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AccountLookTest {
    private val picture = "3f0c58b1a2d94e6f8071b2c3d4e5f607"

    private fun answer(chosen: String = "null", colors: String = """{"color.accent":"#B9A7E8FF"}""", picture: String = "\"${this.picture}\"") =
        """{"status":"success","data":{"chosen":$chosen,"colors":$colors,"picture":$picture}}"""

    /** What somebody picked is for the desktop app. The finished colors are there in either case. */
    @Test
    fun theColorsAreThereWhetherOrNotSomebodyChose() {
        val look = AccountLook(mapOf("color.accent" to "#B9A7E8FF"), picture)
        assertEquals(look, AccountLook.answered(answer()))
        assertEquals(look, AccountLook.answered(answer("""{"colors":{"accent":"#B9A7E8"},"wallpaper":7,"wallpaper_shows":50.0}""")))
        val all = SampleLook.Violet.named
        assertEquals(all, AccountLook.answered(answer(colors = all.entries.joinToString(",", "{", "}") { "\"${it.key}\":\"${it.value}\"" }))?.colors)
    }

    @Test
    fun whatIsNoColorOrNoPictureIsLeftOut() {
        val colors = """{"color.accent":"#B9A7E8FF","color.surface":7,"color.text.muted":null,"color.status":{"error":"#FB7185FF"}}"""
        assertEquals(AccountLook(mapOf("color.accent" to "#B9A7E8FF"), picture), AccountLook.answered(answer(colors = colors)))
        for (name in listOf("null", "7", "\"\"", "\"../last\"", "\"${picture.uppercase()}\"", "\"${picture}0\"")) {
            assertEquals(name, AccountLook(mapOf("color.accent" to "#B9A7E8FF"), null), AccountLook.answered(answer(picture = name)))
        }
    }

    @Test
    fun anythingElseIsNoLook() {
        for (text in listOf("", "<html>", "null", "[]", "{}", """{"data":null}""", """{"data":[]}""", """{"data":{"picture":"$picture"}}""",
            answer(colors = "[]"), answer().dropLast(1))) assertNull(text, AccountLook.answered(text))
    }

    @Test
    fun whatIsWrittenCanBeReadAgain() {
        for (look in listOf(AccountLook(SampleLook.Warm.named, picture), AccountLook(emptyMap(), null))) {
            assertEquals(look, AccountLook.kept(look.written()))
        }
        for (text in listOf("", "\u0000\u0000", "{", "{}", answer())) assertNull(text, AccountLook.kept(text))
    }
}
