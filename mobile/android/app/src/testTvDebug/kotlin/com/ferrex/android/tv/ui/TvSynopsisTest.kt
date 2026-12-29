package com.ferrex.android.tv.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TvSynopsisTest {
    @Test fun shortAndHiddenTextDoNotNeedAReader() {
        assertTrue(tvSynopsisPages("  ").isEmpty())
        assertEquals(listOf("A short story."), tvSynopsisPages(" A short story. "))
    }

    @Test fun theReaderKeepsWordsAndSupplementaryCharactersIntact() {
        val text = "A light on the bay. ".repeat(42).trim()
        val words = tvSynopsisPages(text)
        assertTrue(words.size > 1)
        assertEquals(text, words.joinToString(" "))
        val original = ("灯".repeat(139) + "🌙海").repeat(3)
        val parts = tvSynopsisPages(original)
        assertTrue(parts.size > 1)
        assertEquals(original, parts.joinToString(""))
        assertTrue(parts.none { it.last().isHighSurrogate() || it.first().isLowSurrogate() })
    }
}
