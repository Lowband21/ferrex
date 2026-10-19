package com.ferrex.android.ui.admin

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import com.ferrex.android.core.admin.AdminIdentity
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class AccountEditorFocusStateTest {
    private val identity = AdminIdentity("https://private-origin", "private-account", "private-session")
    private val parent = "user:owned-actor"
    private val child = "permissions:owned-actor"
    private val field = "Display name"
    private val edited = TextFieldValue("Edited nonsecret name", TextRange(3, 9))
    private data class Form(
        val focus: AccountEditorFocusState,
        val generation: Long,
        val value: TextFieldValue,
        val index: Int,
        val offset: Int,
        val edit: () -> Unit,
    )

    @Test fun childReturnKeepsCallerDraftSelectionAndViewportWithoutRevivingItsEditor() = runTest {
        val registry = SaveableStateRegistry(null) { true }
        val route = mutableStateOf(parent)
        var form: Form? = null
        runtime(registry, route, mutableStateOf(0)) { form = it }.use { runtime ->
            runtime.drain()
            val old = form!!
            assertTrue(old.focus.focusChanged(old.generation, field, true))
            old.edit(); runtime.drain()
            assertEquals(field, form!!.focus.activeField)
            // Merely hiding a keyboard has no focus-retirement event. Navigation
            // changes the current route before its outgoing registry is saved.
            route.value = child
            assertNull(old.focus.savedField())
            assertFalse(old.focus.focusChanged(old.generation, field, true))
            runtime.drain()
            val nested = form!!
            assertTrue(nested.focus.focusChanged(nested.generation, "permission:media:read:reason", true))
            route.value = parent
            runtime.drain()
            val returned = form!!
            assertEquals(edited, returned.value)
            assertEquals(4, returned.index); assertEquals(83, returned.offset)
            assertNull(returned.focus.activeField)
            assertNull(returned.focus.restoreField)
            assertFalse(returned.focus.shouldRestore(returned.generation, field))
            // Even after this route is current again, its disposed controller
            // cannot publish a late callback into the restored caller.
            assertFalse(old.focus.focusChanged(old.generation, field, true))
            assertNull(returned.focus.activeField)
            assertTrue(returned.focus.focusChanged(returned.generation, field, true))
        }
    }

    @Test fun currentRouteReflowAndRecreationRetainFocusButRejectRetiredWidgetCallbacks() = runTest {
        val registry = SaveableStateRegistry(null) { true }
        val route = mutableStateOf(parent)
        val geometry = mutableStateOf(0)
        var form: Form? = null
        lateinit var retired: Form
        val saved = runtime(registry, route, geometry) { form = it }.use { runtime ->
            runtime.drain()
            val original = form!!
            assertTrue(original.focus.focusChanged(original.generation, field, true))
            original.edit(); runtime.drain()
            geometry.value++
            runtime.drain()
            val reflowed = form!!
            assertSame(original.focus, reflowed.focus)
            assertTrue(reflowed.focus.shouldRestore(reflowed.generation, field))
            assertFalse(original.focus.focusChanged(original.generation, "Email (optional)", true))
            assertFalse(original.focus.focusChanged(original.generation, field, false))
            assertFalse(original.focus.ownsFocus(original.generation, field))
            // Initial false events from the replacement and unrelated fields
            // must leave its pending focus request intact.
            assertTrue(reflowed.focus.focusChanged(reflowed.generation, field, false))
            assertTrue(reflowed.focus.focusChanged(reflowed.generation, "Email (optional)", false))
            assertTrue(reflowed.focus.shouldRestore(reflowed.generation, field))
            assertTrue(reflowed.focus.focusChanged(reflowed.generation, field, true))
            retired = reflowed
            registry.performSave()
        }
        assertFalse(retired.focus.focusChanged(retired.generation, field, true))
        runtime(SaveableStateRegistry(saved) { true }, route, mutableStateOf(0)) { form = it }.use { runtime ->
            runtime.drain()
            val recreated = form!!
            assertEquals(edited, recreated.value)
            assertEquals(4, recreated.index); assertEquals(83, recreated.offset)
            assertTrue(recreated.focus.shouldRestore(recreated.generation, field))
            // This is the recheck made after the widget's frame suspension:
            // departure cancels a request even before composition disposes it.
            route.value = child
            assertFalse(recreated.focus.shouldRestore(recreated.generation, field))
            assertFalse(recreated.focus.ownsFocus(recreated.generation, field))
            runtime.drain()
        }
    }

    private fun TestScope.runtime(registry: SaveableStateRegistry, route: State<String>, geometry: State<Int>,
        receive: (Form) -> Unit) = Runtime(this, registry) { FormProbe(route, geometry, receive) }

    @Composable private fun FormProbe(route: State<String>, geometry: State<Int>, receive: (Form) -> Unit) {
        val page = route.value
        AccountRouteState(identity, page) {
            val routeIsCurrent = remember(page) { { route.value == page } }
            val focus = rememberAccountEditorFocusState(routeIsCurrent)
            val generation = remember(geometry.value) { focus.beginRestoration() }
            var value by rememberSaveable(stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }
            var scroll by rememberSaveable(stateSaver = LazyListState.Saver) { mutableStateOf(LazyListState()) }
            SideEffect {
                receive(Form(focus, generation, value, scroll.firstVisibleItemIndex, scroll.firstVisibleItemScrollOffset) {
                    value = edited; scroll = LazyListState(4, 83)
                })
            }
        }
    }

    private class Runtime(private val scope: TestScope, registry: SaveableStateRegistry, content: @Composable () -> Unit) : AutoCloseable {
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
