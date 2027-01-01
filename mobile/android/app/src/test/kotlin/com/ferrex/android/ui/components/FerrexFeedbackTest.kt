package com.ferrex.android.ui.components

import android.app.Application
import android.view.KeyEvent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h640dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class FerrexFeedbackTest {
    @Test fun editingAndControlsStayPutAcrossValidationAndToastDismissal() {
        var feedback by mutableStateOf(false)
        var validation by mutableStateOf<String?>(null)
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                val focus = remember { FocusRequester() }
                Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    OutlinedTextField("draft", {}, Modifier.focusRequester(focus).testTag("editor"))
                    FerrexFieldGuidance(validation)
                    if (feedback) FerrexFeedback("Saved", kind = FeedbackKind.Toast)
                    Button({}, Modifier.testTag("next")) { Text("Continue") }
                }
                LaunchedEffect(Unit) { focus.requestFocus() }
            }
        }.use { screen ->
            fun node(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
            val before = node("next").boundsInRoot
            assertTrue(node("editor").config[SemanticsProperties.Focused])
            feedback = true
            validation = "Choose a shorter name."
            screen.settle()
            assertTrue(screen.visible("Saved"))
            assertEquals(before, node("next").boundsInRoot)
            assertTrue(node("editor").config[SemanticsProperties.Focused])
            screen.tap("feedback.dismiss")
            assertFalse(screen.visible("Saved"))
            assertEquals(before, node("next").boundsInRoot)
        }
    }

    @OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
    @Test fun successiveFailuresQueueAndRecoveryUsesTheLatestHandler() {
        var operation by mutableIntStateOf(1)
        var received = 0
        var showing by mutableStateOf(false)
        RenderedScreen(720, 1280, television = true) {
            FerrexTheme(tv = true) {
                val current = operation
                val focus = remember { FocusRequester() }
                val input = LocalInputModeManager.current
                Button({ showing = true }, Modifier.focusRequester(focus)) { Text("Library") }
                LaunchedEffect(Unit) {
                    input.requestInputMode(InputMode.Keyboard)
                    focus.requestFocus()
                }
                if (showing) {
                    FerrexFeedback("First failure", action = FerrexStatusAction("Retry") { received = current })
                    FerrexFeedback("Second failure")
                }
            }
        }.use { screen ->
            assertEquals("Library", screen.focused())
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertTrue(screen.visible("First failure"))
            assertEquals("Dismiss", screen.focused())
            screen.press(KeyEvent.KEYCODE_BACK)
            assertTrue(screen.visible("Second failure"))
            screen.tap("feedback.dismiss")
            assertEquals(0, received)
            assertEquals("Library", screen.focused())
            operation = 2
            screen.settle()
            screen.tap("feedback.review")
            screen.tap("feedback.action.0")
            assertEquals(2, received)
            showing = false
            screen.settle()
            assertNull(screen.says("feedback.review"))
            showing = true
            screen.settle()
            assertTrue(screen.visible("First failure"))
        }
    }

    @Test fun repeatedReadIssuesWaitForReviewAndLeaveTheFocusedEditorInPlace() {
        var failed by mutableStateOf(false)
        var requests = 0
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                val focus = remember { FocusRequester() }
                OutlinedTextField("draft", {}, Modifier.focusRequester(focus).testTag("editor"))
                LaunchedEffect(Unit) { focus.requestFocus() }
                if (failed) FerrexFeedback("Artwork and summaries", kind = FeedbackKind.Issue,
                    action = FerrexStatusAction("Retry") { requests++; failed = false })
            }
        }.use { screen ->
            fun editor() = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "editor" }
            val bounds = editor().boundsInRoot
            repeat(3) {
                failed = true
                screen.settle()
                assertNotNull(screen.says("feedback.review"))
                assertNull(screen.says("feedback.toast"))
                assertNull(screen.says("feedback.dismiss"))
                assertTrue(editor().config[SemanticsProperties.Focused])
                assertEquals(bounds, editor().boundsInRoot)
                failed = false
                screen.settle()
                assertNull(screen.says("feedback.review"))
            }
            failed = true
            screen.settle()
            screen.tap("feedback.review")
            assertTrue(screen.visible("Artwork and summaries"))
            assertEquals(0, requests)
            screen.tap("feedback.action.0")
            assertEquals(1, requests)
            assertNull(screen.says("feedback.review"))
        }
    }

    @Test fun reviewingAToastWaitsForAnExplicitChoiceAndDoesNotRepeatAnAction() {
        var requests = 0
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                Box(Modifier.fillMaxSize())
                FerrexFeedback("Couldn’t update", "Saved progress is still available.", FeedbackKind.WarningToast,
                    action = FerrexStatusAction("Retry", subtitle = "Save this position") { requests++ })
            }
        }.use { screen ->
            assertTrue(screen.visible("Couldn’t update"))
            screen.tap("feedback.dismiss")
            screen.tap("feedback.review")
            assertTrue(screen.visible("Save this position"))
            assertEquals(0, requests)
            screen.press(KeyEvent.KEYCODE_BACK)
            assertEquals(0, requests)
            screen.tap("feedback.review")
            screen.tap("feedback.action.0")
            assertEquals(1, requests)
        }
    }

    @Test fun pendingToastsDiscardStaleWorkAndExpireInOrder() {
        var pending by mutableStateOf(true)
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                Box(Modifier.fillMaxSize())
                FerrexFeedback("One", kind = FeedbackKind.Toast)
                if (pending) FerrexFeedback("Cancelled", kind = FeedbackKind.Toast)
                FerrexFeedback("Three", kind = FeedbackKind.Toast)
            }
        }.use { screen ->
            assertTrue(screen.visible("One"))
            assertFalse(screen.visible("Three"))
            pending = false
            screen.settle()
            screen.advanceFrames(220)
            assertTrue(screen.visible("Three"))
            assertFalse(screen.visible("Cancelled"))
            screen.tap("feedback.dismiss")
            assertNull(screen.says("feedback.toast"))
        }
    }
}
