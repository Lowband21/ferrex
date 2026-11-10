package com.ferrex.android.ui.collections

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.navigation.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Restores the production collection owner beside the retained applied Browse caller. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneCollectionLibraryLifetimeTest {
    @Test fun closingAnUnresolvedInspectionThenRecreatingCannotMixBooleanAndStringSlotsOrLoseTheBrowseCaller() = runTest {
        val libraryId = "00000000-0000-4000-8000-000000000111"
        val envelope = mutableStateOf(PhoneShellRestoreEnvelope(
            RouteRestoreIdentity("http://server", "account", "login", "grant"), movieLibraryId = libraryId))
        val routes = com.ferrex.android.navigation.phoneRoutes({ envelope.value }, { change -> envelope.value = change(envelope.value) })
        val query = LibraryBrowseQuery(sort = BrowseSortField.Title, direction = BrowseSortDirection.Descending,
            search = "10 Cloverfield Lane")
        val selection = LibraryBrowseSelection(applied = query, draft = query)
        assertTrue(routes.retainMovieBrowse(libraryId, selection))
        routes.selectDestination(PhoneShellDestination.Libraries)
        val callerVisit = routes.navigation.rootVisit(PhoneShellDestination.Libraries)
        val inspection = mutableStateOf<String?>("00000000-0000-4000-8000-000000000222")
        var observed: Observation? = null
        var saved: Map<String, List<Any?>> = emptyMap()
        val registry = SaveableStateRegistry(null) { true }
        runtime(registry, inspection, routes) { observed = it }.use { runtime ->
            runtime.drain()
            assertNotNull(observed)
            assertEquals("", observed!!.editorVisit)
            observed!!.openEditor()
            runtime.drain()
            assertEquals("active-browse-editor", observed!!.editorVisit)
            // The query has no projected view while its definition is unresolved. Closing only
            // changes the member editor's identity; its Boolean can join the existing String slot.
            inspection.value = null
            runtime.drain()
            saved = registry.performSave()
            println("saved provider types=" + saved.mapValues { (_, values) -> values.map { value ->
                (value as? State<*>)?.value?.javaClass?.simpleName ?: value?.javaClass?.simpleName ?: "null"
            } })
        }
        observed = null
        runtime(SaveableStateRegistry(saved) { true }, inspection, routes) { observed = it }.use { runtime ->
            runtime.drain()
            val restored = requireNotNull(observed)
            assertFalse(restored.collectionEditorOpen)
            assertFalse(restored.membersEditing)
            assertEquals(selection, restored.browse)
            assertEquals("active-browse-editor", restored.editorVisit)
            assertEquals(callerVisit, routes.navigation.rootVisit(PhoneShellDestination.Libraries))
            assertEquals(PhoneShellDestination.Libraries, routes.selectedDestination)
            assertTrue("Each saved role has its own identity", saved.values.all { it.size == 1 })
        }
    }

    private data class Observation(val collectionEditorOpen: Boolean, val membersEditing: Boolean,
        val browse: LibraryBrowseSelection, val editorVisit: String, val openEditor: () -> Unit)

    private fun TestScope.runtime(registry: SaveableStateRegistry, inspection: State<String?>,
        routes: PhoneRouteState, observed: (Observation) -> Unit) = Runtime(this, registry) {
        Probe(inspection.value, routes, observed)
    }

    @Composable private fun Probe(inspection: String?, routes: PhoneRouteState, observed: (Observation) -> Unit) {
        // The normal Browse host remains present while its unrelated collection owner is restored.
        var editorVisit by rememberSaveable { mutableStateOf("") }
        val owner = rememberPhoneCollectionLibrary(controller = null, binding = null, collectionId = inspection,
            transport = null, resolver = null, libraries = emptyList(), movieLibraries = emptyList(),
            seriesLibraries = emptyList(), cacheScope = null, backdropSize = null, online = false,
            visible = false, viewCurrent = { false }, onConfirmed = {})
        val currentEditorVisit = editorVisit
        val browse = routes.movieBrowse
        SideEffect { observed(Observation(owner.editorOpen, owner.membersEditing, browse, currentEditorVisit,
            { editorVisit = "active-browse-editor" })) }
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
