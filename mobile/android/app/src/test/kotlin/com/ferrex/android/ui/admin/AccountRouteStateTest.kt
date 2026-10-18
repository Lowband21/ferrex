package com.ferrex.android.ui.admin

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import com.ferrex.android.core.admin.AdminIdentity
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Recreates the production route holder from an actual saved registry payload. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class AccountRouteStateTest {
    private val owner = AdminIdentity("https://private-server", "private-account", "private-session")
    private val route = "library:qa"
    private data class Editor(val field: String?, val value: TextFieldValue, val index: Int, val offset: Int)
    private val empty = Editor(null, TextFieldValue(), 0, 0)
    private val edited = Editor("Scan interval (minutes)", TextFieldValue("670", TextRange(1)), 1, 738)

    @Test fun sameAuthorityRestoresSelectionFocusAndScrollWithoutSavingRawIdentity() = runTest {
        val saved = editedRegistry()
        assertFalse(saved.toString().contains(owner.origin))
        assertFalse(saved.toString().contains(owner.userId))
        assertFalse(saved.toString().contains(owner.sessionKey))
        assertEquals(edited, restored(saved, owner, route))
    }

    @Test fun replacementServerAccountSessionOrRouteCannotAdoptAnOldEditor() = runTest {
        val saved = editedRegistry()
        listOf(owner.copy(origin = "https://replacement-server"), owner.copy(userId = "replacement-account"),
            owner.copy(sessionKey = "replacement-session")).forEach { changed ->
            assertEquals(empty, restored(saved, changed, route))
        }
        assertEquals(empty, restored(saved, owner, "library:different"))
    }

    private fun TestScope.editedRegistry(): Map<String, List<Any?>> {
        val registry = SaveableStateRegistry(null) { true }
        var edit: (() -> Unit)? = null
        var observed = empty
        editorRuntime(registry, owner, route, { observed = it }, { edit = it }).use { runtime ->
            runtime.drain(); assertEquals(empty, observed)
            edit!!(); runtime.drain(); assertEquals(edited, observed)
            return registry.performSave()
        }
    }

    private fun TestScope.restored(saved: Map<String, List<Any?>>, identity: AdminIdentity, route: String): Editor {
        val registry = SaveableStateRegistry(saved) { true }
        var observed = empty
        editorRuntime(registry, identity, route, { observed = it }, {}).use { runtime ->
            runtime.drain()
            return observed
        }
    }

    // A recreated Activity enters the same composition call site. Different
    // test lambdas would change Compose's automatic saveable registry keys.
    private fun TestScope.editorRuntime(registry: SaveableStateRegistry, identity: AdminIdentity, route: String,
        observed: (Editor) -> Unit, setEdit: (() -> Unit) -> Unit) =
        Runtime(this, registry) { EditorProbe(identity, route, observed, setEdit) }

    @Composable private fun EditorProbe(identity: AdminIdentity, route: String, observed: (Editor) -> Unit, setEdit: (() -> Unit) -> Unit) {
        AccountRouteState(identity, route) {
            var active by rememberSaveable(identity) { mutableStateOf<String?>(null) }
            var value by rememberSaveable(identity, stateSaver = TextFieldValue.Saver) { mutableStateOf(TextFieldValue()) }
            var scroll by rememberSaveable(stateSaver = LazyListState.Saver) { mutableStateOf(LazyListState()) }
            val current = Editor(active, value, scroll.firstVisibleItemIndex, scroll.firstVisibleItemScrollOffset)
            SideEffect {
                observed(current)
                setEdit { active = edited.field; value = edited.value; scroll = LazyListState(edited.index, edited.offset) }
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
