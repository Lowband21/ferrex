package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.runtime.saveable.SaverScope
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import com.ferrex.android.core.auth.ConnectResult
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvServerConnectRetentionTest {
    private val scope = TvServerForm("connection.change_server", "http://fixture.invalid")
    private val saveScope = object : SaverScope { override fun canBeSaved(value: Any) = true }

    private fun save(form: TvServerConnectPresentation): Any =
        with(tvServerConnectSaver(form.binding)) { requireNotNull(saveScope.save(form)) }

    @Test fun recreationRetainsDraftSelectionTerminalFailureAndSemanticActionFocus() {
        val original = TvServerConnectPresentation(scope)
        original.address = TextFieldValue("http://fixture.invalid/review-draft", TextRange(7, 14))
        original.message = "The controlled server refused this check."
        original.urlFocused = false
        original.actionFocus.record("server-actions", "reset-connection")

        val restored = requireNotNull(tvServerConnectSaver(scope).restore(save(original)))

        assertNotSame(original, restored)
        assertEquals(original.address, restored.address)
        assertEquals(original.message, restored.message)
        assertFalse(restored.busy)
        assertFalse(restored.urlFocused)
        assertEquals("reset-connection", restored.actionFocus.restoreItem("server-actions", listOf("connect", "reset-connection"), "connect"))
        restored.edit(restored.address.copy(selection = TextRange(2)))
        assertEquals(original.message, restored.message) // Selection does not change the attempted URL.
        restored.edit(TextFieldValue("http://different.invalid"))
        assertNull(restored.message) // An old failure cannot describe a newly edited address.
    }

    @Test fun firstFailedCheckContextIsRetainedButDifferentLogicalScopeIsRejected() = runTest {
        val initial = TvServerForm("connection.no_server", null)
        val form = TvServerConnectPresentation(initial)
        form.address = TextFieldValue("http://fixture.invalid:1", TextRange(11))
        val enriched = initial.copy(previousServerUrl = form.address.text)
        form.urlFocused = false
        form.connect(this) {
            form.bind(enriched) // The form's context gains the attempted address before the Error returns.
            ConnectResult.Error("Connection refused")
        }
        runCurrent()

        assertEquals(TextRange(11), form.address.selection)
        assertEquals("Connection refused", form.message)
        assertTrue("a failed check returns focus to the address", form.urlFocused)
        assertFalse(form.busy)
        assertEquals("Connection refused", tvServerConnectSaver(enriched).restore(save(form))?.message)

        val saved = save(form)
        listOf(enriched.copy(previousServerUrl = "http://different.invalid"), enriched.copy(reason = "connection.no_server.reset")).forEach { changed ->
            assertNull(tvServerConnectSaver(changed).restore(saved))
        }
        form.bind(scope)
        assertEquals(scope.previousServerUrl, form.address.text)
        assertNull(form.message)
        assertTrue(form.urlFocused)
    }

    @Test fun runningCheckRestoresRetryableAndCannotPublishIntoChangedScope() = runTest {
        val form = TvServerConnectPresentation(scope)
        val release = CompletableDeferred<Unit>()
        val entered = CompletableDeferred<Unit>()
        form.address = TextFieldValue("http://fixture.invalid:1", TextRange(9))
        form.connect(this) {
            entered.complete(Unit)
            withContext(NonCancellable) { release.await() }
            ConnectResult.Error("Late result from the old scope")
        }
        runCurrent()
        assertTrue(entered.isCompleted)
        assertTrue(form.busy)

        val restored = requireNotNull(tvServerConnectSaver(scope).restore(save(form)))
        assertFalse(restored.busy)
        assertEquals(form.address, restored.address)
        assertTrue(restored.message.orEmpty().contains("interrupted"))

        form.bind(TvServerForm("connection.no_server.reset", null))
        release.complete(Unit)
        runCurrent()
        assertFalse(form.busy)
        assertEquals("", form.address.text)
        assertNull(form.message)
    }

    @Test fun restoredRangeIsSentOnceAfterTheObservedImeInitializationReset() {
        val original = TvServerConnectPresentation(scope)
        original.address = TextFieldValue("http://fixture.invalid/review-draft", TextRange(0, 34))
        val restored = requireNotNull(tvServerConnectSaver(scope).restore(save(original)))
        val wanted = restored.address.selection

        // Native trace: saver and EditorInfo retain the range, then IME resets it after resume.
        restored.edit(restored.address.copy(selection = TextRange(restored.address.text.length)))
        val request = requireNotNull(restored.selectionCorrection)
        assertEquals(wanted, restored.addressToSave.selection)
        restored.finishSelectionRestore(request)
        assertEquals(wanted, restored.address.selection)
        assertNull(restored.selectionCorrection)

        restored.edit(restored.address.copy(selection = TextRange(7)))
        assertEquals(TextRange(7), restored.address.selection)
        assertNull(restored.selectionCorrection) // Ordinary caret moves are not forced back.
    }

    @Test fun userInputAndScopeReplacementCancelQueuedSelectionRestoration() {
        fun pending(): TvServerConnectPresentation {
            val original = TvServerConnectPresentation(scope)
            original.address = TextFieldValue("http://fixture.invalid", TextRange(0, 8))
            return requireNotNull(tvServerConnectSaver(scope).restore(save(original))).also {
                it.edit(it.address.copy(selection = TextRange(it.address.text.length)))
            }
        }
        val editing = pending()
        val oldRequest = requireNotNull(editing.selectionCorrection)
        editing.userEditingStarted() // Actual key/pointer input wins over pending restoration.
        editing.edit(editing.address.copy(selection = TextRange(3)))
        editing.finishSelectionRestore(oldRequest)
        assertEquals(TextRange(3), editing.address.selection)

        val rebound = pending()
        val otherRequest = requireNotNull(rebound.selectionCorrection)
        rebound.bind(TvServerForm("connection.no_server.reset", null))
        rebound.finishSelectionRestore(otherRequest)
        assertEquals("", rebound.address.text)
        assertNull(rebound.selectionCorrection)
    }
}
