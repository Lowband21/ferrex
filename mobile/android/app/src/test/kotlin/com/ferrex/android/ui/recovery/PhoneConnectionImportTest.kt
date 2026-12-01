package com.ferrex.android.ui.recovery

import android.app.Application
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.semantics.*
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.connection.*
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
class PhoneConnectionImportTest {
    @Test fun aNewScanDoesNotInheritAnOlderLookupsBusyStateOrError() {
        val first = "ferrex://connect/v1/first-owner-link"
        val next = "ferrex://connect/v1/second-owner-link"
        val offered = mutableStateOf(ConnectionOffer(1, first))
        val answer = CompletableDeferred<ConnectResult>()
        var calls = 0; var completed = false
        ConnectionChooserRenderHarness("phone-replaced", 1080, 1920, 3f, 1f).use { ui ->
            ui.content {
                PhoneServerConnectScreen(null, null, onConnect = { calls++; answer.await().also { completed = true } },
                    onAction = {}, offered = offered.value)
            }
            ui.click("Connect")
            ui.await { calls == 1 }
            offered.value = ConnectionOffer(2, next)
            ui.frame()
            answer.complete(ConnectResult.Error("Obsolete lookup failure"))
            ui.await { completed }
            assertEquals(1, calls)
            assertTrue(ui.nodes().any { it.config.getOrNull(SemanticsProperties.EditableText)?.text == next })
            assertFalse(ui.nodes().any { it.text().contains("Obsolete lookup failure") })
            val connect = ui.nodes().single { it.text() == "Connect" && it.config.getOrNull(SemanticsActions.OnClick) != null }
            assertNull(connect.config.getOrNull(SemanticsProperties.Disabled))
        }
    }

    @Test fun scannedLinkRequiresConnectAndLookupCanBeCancelledAtLargeText() {
        val link = "ferrex://connect/v1/" + "a".repeat(600)
        val lookingUp = mutableStateOf(false)
        val answer = CompletableDeferred<ConnectResult>()
        var calls = 0; var cancelled = false
        ConnectionChooserRenderHarness("phone", 1080, 1920, 3f, 1.3f).use { ui ->
            ui.content {
                PhoneServerConnectScreen(null, "https://current.example", onConnect = {
                    calls++; assertEquals(link, it); lookingUp.value = true; answer.await()
                }, onAction = {}, onCancel = { cancelled = true }, offered = ConnectionOffer(1, link), lookingUp = lookingUp.value)
            }
            assertEquals(0, calls)
            assertTrue(ui.nodes().any { it.config.getOrNull(SemanticsProperties.EditableText)?.text == link })
            ui.capture("import")
            ui.click("Connect")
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
