package com.ferrex.android.ui.companion

import android.app.Application
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w360dp-h740dp-port-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class MobilePlaylistInputTest {
    @Test
    fun changingAPlaylistTrackRequiresFreshConfirmationEvenForMediaKeys() {
        WatchPartyInputTest().playlistConfirmation(tv = false)
    }
}
