package com.ferrex.android.core.browse

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = android.app.Application::class)
class CatalogTextTest {
    @Test fun subtitleReferencesUseOnlyOpaqueIdentifiersAndKnownFormats() {
        val key = "a".repeat(64)
        val tag = """{"id":"$key","format":"ass","title":"Signs","language":"eng","forced":true,"hearing_impaired":true}"""
        val track = CatalogText.decode("[$tag]".toByteArray()).single()
        assertEquals("eng", track.language)
        assertTrue(track.forced && track.sdh)
        for (bad in listOf("$tag,$tag", tag.replace(key, "other/track"), tag.replace("ass", "../vtt"))) {
            assertTrue(runCatching { CatalogText.decode("[$bad]".toByteArray()) }.isFailure)
        }
    }
}
