package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.connection.ConnectionChooserRenderHarness
import com.ferrex.android.core.connection.text
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvConnectionCodeTest {
    @Test fun cancelRemainsAnEnabledActionDuringCodeLookup() {
        val link = "https://directory.example/ferrex-connect/join/0123456789"
        val lookingUp = mutableStateOf(false)
        val answer = CompletableDeferred<ConnectResult>()
        var calls = 0; var cancelled = false
        ConnectionChooserRenderHarness("tv", 1920, 1080, 1f, 1f).use { ui ->
            ui.content {
                TvServerConnectScreen(null, link, onConnect = {
                    calls++; assertEquals(link, it); lookingUp.value = true; answer.await()
                }, onAction = {}, onCancel = { cancelled = true }, lookingUp = lookingUp.value)
            }
            assertEquals(0, calls)
            ui.capture("code")
            ui.click("Retry / Connect")
            ui.await { calls == 1 }
            assertEquals(1, calls)
            ui.capture("lookup")
            ui.click("Cancel")
            assertTrue(cancelled)
            lookingUp.value = false
            answer.complete(ConnectResult.Error("Could not look up that connection. Ask the owner for a new code link."))
            ui.await { ui.nodes().any { it.text().contains("Could not look up that connection") } }
            ui.capture("error")
            assertEquals(1, calls)
        }
    }
}
