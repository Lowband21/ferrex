package com.ferrex.android.ui.home

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Exercises production effect/key lifetime through real recomposition, without a device fixture. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class BrowseQueryLifetimeTest {
    private val library = LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)

    @Test fun ordinaryDetailsReturnKeepsTheAccessorAndAcknowledgedQueryWithoutAnotherSyncOrRead() = runTest {
        val binding = indexBinding()
        val transport = FakeScopedIndexTransport(binding)
        val controls = LibraryBrowseControls(transport, LibraryIndexController(transport, StandardTestDispatcher(testScheduler)))
        controls.bind(binding, library); controls.refreshApplied()
        val accepted = controls.state.value.order!!
        var visible by mutableStateOf(true)
        var cacheAccessor: Any = Any()
        val originalAccessor = cacheAccessor
        var syncs = 0
        val repository = Any()
        Runtime(this) {
            RememberBrowseMovieCacheEntry(repository, binding, library, visible, online = true, cacheReady = true) {
                syncs++; cacheAccessor = Any(); controls.refreshApplied()
            }
        }.use { runtime ->
            runtime.drain()
            repeat(3) { visible = false; runtime.drain(); visible = true; runtime.drain() }
            assertEquals(0, syncs)
            assertSame(originalAccessor, cacheAccessor)
            assertSame(accepted, controls.state.value.order)
            assertTrue(controls.admitted(accepted))
            assertEquals(1, transport.requests.size)
        }
        controls.close()
    }

    @Test fun missingCacheWaitsForVisibleOnlineEntryAndDoesNotTurnFailureIntoAReturnRetryLoop() = runTest {
        val binding = indexBinding()
        var visible by mutableStateOf(false)
        var online by mutableStateOf(false)
        var cacheReady by mutableStateOf(false)
        var syncs = 0
        val repository = Any()
        Runtime(this) {
            RememberBrowseMovieCacheEntry(repository, binding, library, visible, online, cacheReady) { syncs++ }
        }.use { runtime ->
            runtime.drain(); visible = true; runtime.drain(); assertEquals(0, syncs)
            online = true; runtime.drain(); assertEquals(1, syncs)
            visible = false; runtime.drain(); visible = true; runtime.drain(); assertEquals(1, syncs)
            cacheReady = true; runtime.drain(); cacheReady = false; runtime.drain()
            assertEquals(1, syncs) // A failed/cleared cache in this entry uses explicit Retry.
        }
    }

    @Test fun changedAuthorityCancelsOldSyncAndAllowsOneFreshAdmissionButSeriesNeverSyncs() = runTest {
        var binding by mutableStateOf<LibraryIndexBinding?>(indexBinding())
        var selected by mutableStateOf(library)
        val started = mutableListOf<LibraryIndexBinding>()
        val cancelled = mutableListOf<LibraryIndexBinding>()
        val repository = Any()
        Runtime(this) {
            val captured = binding
            RememberBrowseMovieCacheEntry(repository, captured, selected, visible = true, online = true, cacheReady = false) {
                started += captured!!
                try { awaitCancellation() } finally { cancelled += captured }
            }
        }.use { runtime ->
            runtime.drain(); assertEquals(1, started.size)
            binding = null; runtime.drain(); assertEquals(started, cancelled)
            binding = indexBinding(login = "new-login"); runtime.drain(); assertEquals(2, started.size)
            selected = library.copy(kind = LibraryKind.Series); runtime.drain()
            assertEquals(2, started.size); assertEquals(started, cancelled)
        }
    }

    @Test fun acknowledgedApplyChangingGridScopePreservesOpenDisclosureScrollAndFocusUntilANewModalVisit() = runTest {
        var visit by mutableStateOf("visit-one")
        var gridFocus by mutableStateOf(Any())
        val capturedFocus = gridFocus
        var captured: Any? = null
        var editFocus: Any? = null
        var scroll: LazyListState? = null
        var disclosure = ""
        var openDisclosure: (() -> Unit)? = null
        Runtime(this) {
            BrowseQueryModalVisit(visit, gridFocus) { focus ->
                var page by remember { mutableStateOf("overview") }
                val inputFocus = remember { Any() }
                val list = remember { LazyListState(7, 23) }
                SideEffect {
                    captured = focus; editFocus = inputFocus; scroll = list; disclosure = page
                    openDisclosure = { page = "year" }
                }
            }
        }.use { runtime ->
            runtime.drain(); openDisclosure!!(); runtime.drain()
            val originalEditFocus = editFocus; val originalScroll = scroll
            gridFocus = Any(); runtime.drain() // Apply admitted a new query, while a later edit keeps the modal open.
            assertEquals("year", disclosure)
            assertSame(capturedFocus, captured)
            assertSame(originalEditFocus, editFocus)
            assertSame(originalScroll, scroll)
            assertEquals(7, scroll!!.firstVisibleItemIndex); assertEquals(23, scroll!!.firstVisibleItemScrollOffset)
            visit = "visit-two"; runtime.drain()
            assertEquals("overview", disclosure)
            assertSame(gridFocus, captured)
            assertNotSame(originalEditFocus, editFocus)
        }
    }

    private class Runtime(private val scope: TestScope, content: @Composable () -> Unit) : AutoCloseable {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent(content)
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
