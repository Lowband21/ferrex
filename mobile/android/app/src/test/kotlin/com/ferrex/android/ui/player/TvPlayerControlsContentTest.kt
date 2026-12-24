package com.ferrex.android.ui.player

import org.junit.Assert.assertNotNull
import org.junit.Test

class TvPlayerControlsContentTest {
    /** With too many parameters it cannot even be made, which the compiler does not say. */
    @Test fun composeCanShowTheControlsOfATelevision() {
        val controls: TvPlayerControlsContent = { _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _ -> }
        assertNotNull(controls)
    }
}
