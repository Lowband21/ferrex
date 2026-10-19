package com.ferrex.android.ui.home

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Uses production chooser state and a real saved registry, including a fresh composition. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class LibraryChooserLifetimeTest {
    private data class Authority(val route: String, val grant: String, val epoch: Long)
    private val original = Authority("private-server:private-account:private-session", "private-grant", 7)
    private val replacements = listOf(
        original.copy(route = "replacement-server:private-account:private-session"),
        original.copy(route = "private-server:replacement-account:private-session"),
        original.copy(route = "private-server:private-account:replacement-session"),
        original.copy(grant = "replacement-grant"),
        original.copy(epoch = 8),
    )

    @Test fun savedChooserReopensForTheSameAuthorityAndDismissalSurvivesAnotherRecreation() = runTest {
        val saved = openRegistry()
        var dismissed: Map<String, List<Any?>> = emptyMap()
        val registry = SaveableStateRegistry(saved) { true }
        var request: MutableState<Boolean>? = null
        runtime(registry, mutableStateOf(original)) { request = it }.use { runtime ->
            runtime.drain()
            assertTrue(request!!.value)
            request!!.value = false
            runtime.drain()
            dismissed = registry.performSave()
        }
        assertFalse(restoredRequest(dismissed, original))
        assertFalse(saved.toString().contains(original.route))
        assertFalse(saved.toString().contains(original.grant))
    }

    @Test fun restoredChooserCannotBeAdoptedByAnotherServerAccountSessionGrantOrEpoch() = runTest {
        val saved = openRegistry()
        replacements.forEach { authority -> assertFalse(authority.toString(), restoredRequest(saved, authority)) }
    }

    @Test fun liveAuthorityReplacementRetiresTheOldRequestEvenWhenAnOldCallbackRuns() = runTest {
        replacements.forEach { replacement ->
            val authority = mutableStateOf(original)
            var request: MutableState<Boolean>? = null
            runtime(SaveableStateRegistry(null) { true }, authority) { request = it }.use { runtime ->
                runtime.drain()
                val oldRequest = request!!
                oldRequest.value = true
                runtime.drain()
                assertTrue(request!!.value)
                authority.value = replacement
                runtime.drain()
                assertFalse(request!!.value)
                oldRequest.value = false
                oldRequest.value = true
                runtime.drain()
                assertFalse(request!!.value)
                authority.value = original
                runtime.drain()
                assertFalse(request!!.value)
            }
        }
    }

    private fun TestScope.openRegistry(): Map<String, List<Any?>> {
        val registry = SaveableStateRegistry(null) { true }
        var request: MutableState<Boolean>? = null
        runtime(registry, mutableStateOf(original)) { request = it }.use { runtime ->
            runtime.drain()
            assertFalse(request!!.value)
            request!!.value = true
            runtime.drain()
            assertTrue(request!!.value)
            return registry.performSave()
        }
    }

    private fun TestScope.restoredRequest(saved: Map<String, List<Any?>>, authority: Authority): Boolean {
        var request: MutableState<Boolean>? = null
        runtime(SaveableStateRegistry(saved) { true }, mutableStateOf(authority)) { request = it }.use { runtime ->
            runtime.drain()
            return request!!.value
        }
    }

    // Recreation must enter the same call site so positional saveable keys remain comparable.
    private fun TestScope.runtime(registry: SaveableStateRegistry, authority: State<Authority>,
        observed: (MutableState<Boolean>) -> Unit) = Runtime(this, registry) { ChooserProbe(authority.value, observed) }

    @Composable private fun ChooserProbe(authority: Authority, observed: (MutableState<Boolean>) -> Unit) {
        val request = rememberLibraryChooserRequest(authority.route, authority.grant, authority.epoch)
        SideEffect { observed(request) }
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
