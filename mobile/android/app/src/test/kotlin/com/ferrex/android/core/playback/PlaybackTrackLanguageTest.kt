package com.ferrex.android.core.playback

import org.junit.Assert.*
import org.junit.Test

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [28], application = android.app.Application::class)
class PlaybackTrackLanguageTest {
    @Test fun equivalentDesktopAndMedia3LanguageCodesKeepSupportedTracksAvailable() {
        for ((native, preferred) in listOf("en" to "eng", "en-US" to "eng", "fr-CA" to "fra", "ja" to "jpn")) {
            assertTrue("$native must satisfy $preferred", playbackLanguageMatches(native, preferred))
            assertTrue("$preferred must satisfy $native", playbackLanguageMatches(preferred, native))
        }
        assertFalse(playbackLanguageMatches("ja", "eng"))
        assertFalse(playbackLanguageMatches(null, "eng"))
        assertFalse(playbackLanguageMatches("und", "eng"))
        assertTrue(playbackLanguageMatches(null, null))
    }
}
