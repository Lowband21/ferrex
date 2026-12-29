package com.ferrex.android.core.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CatalogHlsTest {
    @Test fun canReadOnlyTheSelectedLocalRenditions() {
        val root = "ferrex-catalog://current/hls/"
        for (name in listOf("main.m3u8", "v0.m3u8", "a0.mp4", "v2-722.m4s", "a0-0.m4s")) {
            assertEquals(name, hlsName(root + name))
        }
        for (name in listOf("file:///etc/passwd", "http://example.test/segment", "data:audio/mp4,",
            root + "v0.mp4?token=1", root + "a1-0.m4s#private", root + "../main.m3u8",
            root + "%2e%2e/main.m3u8", root + "v0/-1.m4s", root + "options",
            "ferrex-catalog://another/hls/main.m3u8")) assertNull(hlsName(name))
    }
}
