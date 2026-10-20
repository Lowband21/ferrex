package com.ferrex.android.ui.search

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneSearchQueryLifetimeTest {
    @Test fun focusedMiddleCaretAndImeSurviveFreshCompositionAndNextImeCommit() = runTest {
        val rig = Rig()
        val registry = SaveableStateRegistry(null) { true }
        var form: Form? = null
        val saved = runtime(registry, rig) { form = it }.use { host ->
            host.drain()
            val f = form!!
            f.input.focusChanged(f.widget, true, true)
            f.input.keyboardChanged(f.widget, true, true)
            f.change(f.input.value.copy(selection = TextRange(3)))
            host.drain()
            // Losing an Activity's window is not an explicit end of query editing.
            rig.window.value = false
            f.input.focusChanged(f.widget, false, false)
            f.input.keyboardChanged(f.widget, false, false)
            host.drain()
            assertTrue(f.input.savedFocus()); assertTrue(f.input.savedIme())
            registry.performSave()
        }
        rig.window.value = true
        runtime(SaveableStateRegistry(saved) { true }, rig) { form = it }.use { host ->
            host.drain()
            val f = form!!
            assertEquals(TextRange(3), f.input.value.selection)
            assertTrue(f.input.shouldRestore(f.widget)); assertTrue(f.input.imeWanted)
            // The replacement widget's initial blur/inset must not erase pending intent.
            f.input.focusChanged(f.widget, false, true)
            f.input.keyboardChanged(f.widget, false, true)
            assertTrue(f.input.shouldRestore(f.widget))
            f.input.focusChanged(f.widget, true, true)
            f.input.finishRestore(f.widget)
            f.input.keyboardChanged(f.widget, false, true)
            assertTrue(f.input.imeWanted)
            f.input.keyboardChanged(f.widget, true, true)
            val processor = EditProcessor().also { it.reset(f.input.value, null) }
            f.change(processor.apply(listOf(CommitTextCommand("Q", 1))))
            host.drain()
            assertEquals("12 QMonkeys", f.input.value.text)
            assertEquals(TextRange(4), f.input.value.selection)
            assertFalse(f.input.shouldRestore(f.widget))
        }
    }

    @Test fun explicitlyHiddenKeyboardStaysHiddenWhileSelectionAndLogicalFocusRestore() = runTest {
        val rig = Rig()
        val registry = SaveableStateRegistry(null) { true }
        var form: Form? = null
        val saved = runtime(registry, rig) { form = it }.use { host ->
            host.drain()
            val f = form!!
            f.input.focusChanged(f.widget, true, true)
            f.input.keyboardChanged(f.widget, true, true)
            f.change(f.input.value.copy(selection = TextRange(2, 5)))
            f.input.keyboardChanged(f.widget, false, true) // Ordinary keyboard Back.
            host.drain()
            assertTrue(f.input.savedFocus()); assertFalse(f.input.savedIme())
            registry.performSave()
        }
        runtime(SaveableStateRegistry(saved) { true }, rig) { form = it }.use { host ->
            host.drain()
            val f = form!!
            assertEquals(TextRange(2, 5), f.input.value.selection)
            assertTrue(f.input.shouldRestore(f.widget)); assertFalse(f.input.imeWanted)
            f.input.focusChanged(f.widget, true, true); f.input.finishRestore(f.widget)
            f.input.keyboardChanged(f.widget, true, true) // Ignore a transient pre-hide inset.
            assertFalse(f.input.imeWanted)
            f.input.keyboardChanged(f.widget, false, true)
            assertTrue(f.input.hasFocus(f.widget)); assertFalse(f.input.imeWanted)
        }
    }

    @Test fun titleDepartureSavesSelectionButDoesNotReviveEditingOnBack() = runTest {
        val rig = Rig()
        val registry = SaveableStateRegistry(null) { true }
        var form: Form? = null
        lateinit var retired: Form
        val saved = runtime(registry, rig) { form = it }.use { host ->
            host.drain(); retired = form!!
            retired.input.focusChanged(retired.widget, true, true)
            retired.input.keyboardChanged(retired.widget, true, true)
            retired.change(retired.input.value.copy(selection = TextRange(3)))
            rig.current.value = false
            assertFalse(retired.change(TextFieldValue("late old query")))
            host.drain()
            registry.performSave()
        }
        rig.current.value = true
        runtime(SaveableStateRegistry(saved) { true }, rig) { form = it }.use { host ->
            host.drain()
            assertEquals("12 Monkeys", form!!.input.value.text)
            assertEquals(TextRange(3), form!!.input.value.selection)
            assertFalse(form!!.input.shouldRestore(form!!.widget))
            assertFalse(form!!.input.savedFocus()); assertFalse(form!!.input.savedIme())
            assertFalse(retired.change(TextFieldValue("disposed editor")))
            assertEquals("12 Monkeys", rig.query.value)
        }
    }

    @Test fun replacedWidgetsAndDifferentAdmittedContextsCannotEditTheCurrentQuery() = runTest {
        val rig = Rig()
        var form: Form? = null
        runtime(SaveableStateRegistry(null) { true }, rig) { form = it }.use { host ->
            host.drain()
            val old = form!!
            old.input.focusChanged(old.widget, true, true)
            val replacement = old.input.beginWidget()
            old.input.focusChanged(old.widget, false, true)
            old.input.endWidget(old.widget, true)
            assertTrue(old.input.shouldRestore(replacement))
            assertFalse(old.input.hasFocus(old.widget))
            assertFalse(old.change(TextFieldValue("retiring widget")))
            old.input.focusChanged(replacement, true, true)
            old.input.finishRestore(replacement)
            assertTrue(old.input.hasFocus(replacement))
            rig.identity.value = "different-admitted-search"
            rig.query.value = "Other title"
            host.drain()
            assertNotSame(old.input, form!!.input)
            assertEquals("Other title", form!!.input.value.text)
            assertFalse(form!!.input.savedFocus())
            assertFalse(old.input.change(replacement, TextFieldValue("retired context")))
            assertEquals("Other title", rig.query.value)
            form!!.input.focusChanged(form!!.widget, true, true)
            assertTrue(form!!.input.clear())
            rig.query.value = ""
            host.drain()
            assertEquals("", form!!.input.value.text)
            assertFalse(form!!.input.savedFocus()); assertFalse(form!!.input.savedIme())
        }
    }

    private class Rig {
        val identity = mutableStateOf("admitted-search")
        val query = mutableStateOf("12 Monkeys")
        val current = mutableStateOf(true)
        val window = mutableStateOf(true)
    }
    private data class Form(val input: PhoneSearchQueryInput, val widget: Long, val change: (TextFieldValue) -> Boolean)
    private fun TestScope.runtime(registry: SaveableStateRegistry, rig: Rig, receive: (Form) -> Unit) =
        Runtime(this, registry) { Probe(rig, receive) }

    @Composable private fun Probe(rig: Rig, receive: (Form) -> Unit) {
        val input = rememberPhoneSearchQueryInput(rig.identity.value, rig.query.value) { rig.current.value }
        val widget = remember(input) { input.beginWidget() }
        val window by rememberUpdatedState(rig.window.value)
        DisposableEffect(input, widget) { onDispose { input.endWidget(widget, window) } }
        SideEffect { receive(Form(input, widget) { next ->
            if (input.change(widget, next)) { rig.query.value = next.text; true } else false
        }) }
    }

    private class Runtime(private val scope: TestScope, registry: SaveableStateRegistry,
        content: @Composable () -> Unit) : AutoCloseable {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent { CompositionLocalProvider(LocalSaveableStateRegistry provides registry, content = content) }
        }
        fun drain() = repeat(3) {
            scope.runCurrent(); Snapshot.sendApplyNotifications(); scope.runCurrent()
            clock.sendFrame(++frame * 16_666_667L); scope.runCurrent()
        }
        override fun close() { composition.dispose(); recomposer.close(); scope.runCurrent() }
    }
    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
