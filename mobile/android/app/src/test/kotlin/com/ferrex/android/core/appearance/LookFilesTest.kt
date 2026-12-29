package com.ferrex.android.core.appearance

import java.io.File
import java.io.IOException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class LookFilesTest {
    @get:Rule val folder = TemporaryFolder()
    private val root by lazy { File(folder.root, "look") }
    private val files by lazy { LookFiles(root) }

    private val anna = "a1".repeat(32)
    private val ben = "b2".repeat(32)
    private val violet = AccountLook(mapOf("color.accent" to "#B9A7E8FF"), "1".repeat(32))
    private val warm = AccountLook(mapOf("color.accent" to "#F08A7AFF"), "2".repeat(32))
    private val lights = byteArrayOf(1, 2, 3)
    private val others = byteArrayOf(4, 5)

    private fun names(account: String) = File(root, account).list().orEmpty().toSet()

    @Test
    fun everyAccountHasItsOwnLookAndTheNextStartFindsIt() {
        assertNull(files.last())
        assertNull(files.look(anna))
        files.keep(anna, violet, lights)
        files.keep(ben, warm, others)
        files.use(anna)
        files.use(ben)

        val next = LookFiles(root)
        assertEquals(ben, next.last())
        assertEquals(violet, next.look(anna))
        assertEquals(warm, next.look(ben))
        assertArrayEquals(lights, next.picture(anna, violet.picture!!))
        assertArrayEquals(others, next.picture(ben, warm.picture!!))
        assertNull(next.picture(anna, warm.picture!!))
    }

    @Test
    fun onlyTheNewestPictureStays() {
        files.keep(anna, violet, lights)
        File(root, "$anna/${warm.picture}.picture.next").writeText("half of it, and then the battery was empty")
        files.keep(anna, violet.copy(colors = warm.colors))
        assertEquals(setOf("look.json", "${violet.picture}.picture"), names(anna))
        files.keep(anna, warm, others)
        assertEquals(setOf("look.json", "${warm.picture}.picture"), names(anna))
        files.keep(anna, warm.copy(picture = null))
        assertEquals(setOf("look.json"), names(anna))
    }

    @Test
    fun whatCannotBeReadIsNotThere() {
        files.keep(anna, violet, lights)
        val look = File(root, "$anna/look.json")
        for (text in listOf("", "{", "\u0000\u0000", "null", """{"colors":7}""")) {
            look.writeText(text)
            assertNull(text, files.look(anna))
        }
        look.delete()
        look.mkdirs()
        assertNull(files.look(anna))
        for (text in listOf("", "../$anna", anna.uppercase(), "$anna\n", anna + anna)) {
            File(root, "last").writeText(text)
            assertNull(text, files.last())
        }
    }

    @Test
    fun whenNothingCanBeWrittenTheOldLookIsStillWhole() {
        files.keep(anna, violet, lights)
        files.use(anna)
        // A folder stands where the new files would go.
        File(root, "$anna/look.json.next").mkdirs()
        File(root, "last.next").mkdirs()
        assertThrows(IOException::class.java) { files.keep(anna, warm, others) }
        assertThrows(IOException::class.java) { files.use(ben) }
        assertEquals(violet, files.look(anna))
        assertArrayEquals(lights, files.picture(anna, violet.picture!!))
        assertEquals(anna, files.last())
    }

    @Test
    fun aWriteThatFailsLeavesNothingHalfWritten() {
        files.keep(anna, violet, lights)
        // The new picture can be written, but its place is taken.
        File(root, "$anna/${warm.picture}.picture/something").mkdirs()
        assertThrows(IOException::class.java) { files.keep(anna, warm, others) }
        assertEquals(setOf("look.json", "${violet.picture}.picture", "${warm.picture}.picture"), names(anna))
        assertEquals(violet, files.look(anna))
    }

    @Test
    fun whatEarlierVersionsKeptGoes() {
        val background = File(folder.root, "appearance").apply { mkdirs() }
        File(background, "finished.rgba").writeBytes(lights)
        val state = File(folder.root, "state.json").apply { writeText("{}") }
        val files = LookFiles(root, outdated = listOf(background, state, File(folder.root, "never there")))
        files.keep(anna, violet, lights)
        files.deleteOutdated()
        assertFalse(background.exists())
        assertFalse(state.exists())
        assertEquals(violet, files.look(anna))
    }
}
