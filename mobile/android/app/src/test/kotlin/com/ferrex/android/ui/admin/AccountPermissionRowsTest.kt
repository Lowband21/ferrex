package com.ferrex.android.ui.admin

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.snapshots.Snapshot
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
class AccountPermissionRowsTest {
    private val owner = AdminIdentity("https://private-origin", "private-account", "private-session")
    private val actor = "target-a"
    private val first = "libraries:create"
    private val second = "media:read"
    private val firstDraft = AccountPermissionRowDraft(true, "First nonsecret reason")
    private val secondDraft = AccountPermissionRowDraft(false, "Independent nonsecret reason")

    @Test fun evictedRowsAndAnEmptyRestoringCatalogueKeepIndependentDrafts() = runTest {
        val registry = SaveableStateRegistry(null) { true }
        val visible = mutableStateOf(listOf(first, second))
        val active = mutableSetOf<String>()
        var rows: AccountPermissionRows? = null
        val saved = runtime(registry, owner, actor, visible, active) { rows = it }.use { runtime ->
            runtime.drain()
            rows!!.toggle(first); rows!!.editReason(first, firstDraft.reason)
            rows!!.toggle(second); rows!!.editReason(second, secondDraft.reason); rows!!.toggle(second)
            visible.value = listOf(second)
            runtime.drain()
            assertEquals(setOf(second), active)
            assertEquals(firstDraft, rows!![first])
            registry.performSave()
        }
        // A restored route may have no catalogue items until its read finishes.
        // Saving in that interval must not discard either permission's draft.
        val loadingRegistry = SaveableStateRegistry(saved) { true }
        val savedWhileLoading = runtime(loadingRegistry, owner, actor, mutableStateOf(emptyList()), mutableSetOf()) { rows = it }.use { runtime ->
            runtime.drain()
            assertEquals(firstDraft, rows!![first]); assertEquals(secondDraft, rows!![second])
            loadingRegistry.performSave()
        }
        runtime(SaveableStateRegistry(savedWhileLoading) { true }, owner, actor, mutableStateOf(listOf(second, first)), mutableSetOf()) { rows = it }.use { runtime ->
            runtime.drain()
            assertEquals(firstDraft, rows!![first]); assertEquals(secondDraft, rows!![second])
            rows!!.toggle(first); runtime.drain()
            assertEquals(firstDraft.copy(expanded = false), rows!![first])
        }
    }

    @Test fun replacementAuthenticatedOwnerOrTargetCannotAdoptPermissionDrafts() = runTest {
        val registry = SaveableStateRegistry(null) { true }
        var rows: AccountPermissionRows? = null
        val saved = runtime(registry, owner, actor, mutableStateOf(listOf(first)), mutableSetOf()) { rows = it }.use { runtime ->
            runtime.drain(); rows!!.toggle(first); rows!!.editReason(first, firstDraft.reason)
            runtime.drain(); registry.performSave()
        }
        assertFalse(saved.toString().contains(owner.origin))
        assertFalse(saved.toString().contains(owner.userId))
        assertFalse(saved.toString().contains(owner.sessionKey))
        val replacements = listOf(
            owner.copy(origin = "https://other-origin") to actor,
            owner.copy(userId = "other-account") to actor,
            owner.copy(sessionKey = "other-session") to actor,
            owner to "target-b",
        )
        for ((identity, target) in replacements) {
            runtime(SaveableStateRegistry(saved) { true }, identity, target, mutableStateOf(listOf(first)), mutableSetOf()) { rows = it }.use { runtime ->
                runtime.drain()
                assertEquals(AccountPermissionRowDraft(), rows!![first])
            }
        }
    }

    private fun TestScope.runtime(registry: SaveableStateRegistry, identity: AdminIdentity, target: String,
        visible: State<List<String>>, active: MutableSet<String>, receive: (AccountPermissionRows) -> Unit) =
        Runtime(this, registry) { PermissionProbe(identity, target, visible, active, receive) }

    @Composable private fun PermissionProbe(identity: AdminIdentity, target: String, visible: State<List<String>>,
        active: MutableSet<String>, receive: (AccountPermissionRows) -> Unit) {
        AccountRouteState(identity, "permissions:$target") {
            val rows = rememberAccountPermissionRows()
            SideEffect { receive(rows) }
            visible.value.forEach { permission -> key(permission) {
                DisposableEffect(permission) {
                    active += permission
                    onDispose { active -= permission }
                }
            } }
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
