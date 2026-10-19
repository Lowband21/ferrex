package com.ferrex.android.ui.home

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionAuthoringBinding
import com.ferrex.android.core.collections.CollectionAuthority
import com.ferrex.android.core.home.*
import com.ferrex.android.ui.collections.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLog
import java.nio.file.Files

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneHomeChannelSelectionOwnerTest {
    @Test fun recreationRetainsTheNestedChooserAndOrderedDraftButBackCancelAndNewEditorVisitsDiscardIt() = runTest {
        val rig = Rig(this)
        try {
            rig.ready()
            var saved: Map<String, List<Any?>>
            lateinit var edited: HomeLayoutDraft
            lateinit var retired: PhoneHomeChannelSelectionBinding
            val registry = SaveableStateRegistry(null) { true }
            Runtime(this, rig, registry, approvedEditor = true).use { runtime ->
                runtime.drain()
                runtime.authoring!!.openHome(false); runtime.drain()
                runtime.management.onPinned("continue_watching", false); runtime.drain()
                edited = requireNotNull(rig.home.state.value.draft)
                runtime.entry!!.invoke(); runtime.drain()
                selectInReverseOrder(runtime)
                retired = requireNotNull(runtime.owner.selection)
                saved = registry.performSave()
            }
            // Activities recreate their lifecycle and callbacks; production retains
            // the application/service actors. Start below RESUMED with a fresh read scene.
            val recreatedLifecycle = OwnerLifecycle(Lifecycle.State.CREATED)
            rig.feature.controller.showDirectory()
            val restoredRegistry = SaveableStateRegistry(saved) { true }
            Runtime(this, rig, restoredRegistry, approvedEditor = true, lifecycleOwner = recreatedLifecycle).use { runtime ->
                runtime.drain()
                assertNotNull("The retained outer Home editor is still open", runtime.authoring!!.home)
                assertNotNull(runtime.owner.selection)
                assertFalse(runtime.owner.selection!!.canEdit)
                recreatedLifecycle.registry.currentState = Lifecycle.State.RESUMED; runtime.drain()
                val restored = requireNotNull(runtime.owner.selection) { "Recreation closed the nested channel chooser" }
                assertEquals(listOf(CH_SOURCE, CH_CHANNEL), restored.selectedChannelIds)
                assertTrue(restored.canEdit); assertTrue(restored.canUseSelection)
                assertEquals(edited, rig.home.state.value.draft)
                // Disposed activity callbacks cannot edit or apply the restored visit.
                retired.onSelected(CH_SOURCE, false); retired.onUseSelection(); retired.onBack(); runtime.drain()
                assertEquals(listOf(CH_SOURCE, CH_CHANNEL), runtime.owner.selection!!.selectedChannelIds)
                assertEquals(edited, rig.home.state.value.draft)
                runtime.owner.selection!!.onBack(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertEquals(edited, rig.home.state.value.draft)
                saved = restoredRegistry.performSave()
                rig.assertNoPersistence()
            }
            val afterBackRegistry = SaveableStateRegistry(saved) { true }
            Runtime(this, rig, afterBackRegistry, approvedEditor = true).use { runtime ->
                runtime.drain()
                assertNull("Explicit nested Back stays closed after recreation", runtime.owner.selection)
                assertNotNull(runtime.authoring!!.home)
                assertEquals(edited, rig.home.state.value.draft)
                runtime.entry!!.invoke(); runtime.drain()
                assertEquals(emptyList<String>(), runtime.owner.selection!!.selectedChannelIds)
                runtime.owner.selection!!.onSelected(CH_CHANNEL, true); runtime.drain()
                // Compose may batch leaving one editor and opening the next. The actor
                // retains the same outer draft; this must still be a distinct UI visit.
                runtime.authoring!!.leaveHome(); runtime.authoring!!.openHome(false); runtime.drain()
                assertNotNull(runtime.authoring!!.home)
                assertNull("A different Home editor cannot inherit its predecessor's chooser", runtime.owner.selection)
                assertEquals(edited, rig.home.state.value.draft)
                runtime.entry!!.invoke(); runtime.drain()
                assertEquals(emptyList<String>(), runtime.owner.selection!!.selectedChannelIds)
                runtime.owner.selection!!.onBack(); runtime.drain()
                runtime.authoring!!.home!!.onCancel(); runtime.drain()
                assertNull(runtime.authoring!!.home); assertNull(runtime.owner.selection)
                assertNull(rig.home.state.value.draft)
                saved = afterBackRegistry.performSave()
                rig.assertNoPersistence()
            }
            Runtime(this, rig, SaveableStateRegistry(saved) { true }, approvedEditor = true).use { runtime ->
                runtime.drain()
                assertNull(runtime.authoring!!.home); assertNull(runtime.owner.selection)
                runtime.authoring!!.openHome(false); runtime.drain()
                val fresh = requireNotNull(rig.home.state.value.draft)
                assertNotEquals(edited.id, fresh.id)
                assertTrue(fresh.rows.single { it.row_key == "continue_watching" }.pinned)
                runtime.entry!!.invoke(); runtime.drain()
                assertEquals(emptyList<String>(), runtime.owner.selection!!.selectedChannelIds)
                runtime.owner.selection!!.onBack(); runtime.drain()
                runtime.authoring!!.home!!.onCancel(); runtime.drain()
                rig.assertNoPersistence()
            }
        } finally { rig.close() }
    }

    @Test fun editedHomeDraftSurvivesNestedBackAndReceivesOrderedSelectionWithoutSaving() = runTest {
        val rig = Rig(this)
        try {
            rig.ready()
            Runtime(this, rig).use { runtime ->
                runtime.drain()
                val first = rig.home.state.value.draft!!
                val heldBeforeEdit = runtime.entry!!
                runtime.management.onPinned("continue_watching", false)
                runtime.drain()
                val edited = rig.home.state.value.draft!!
                assertNotEquals(first.id, edited.id)
                assertFalse(edited.rows.single { it.row_key == "continue_watching" }.pinned)
                assertTrue(edited.channels is HomeChannelsChange.Keep)
                assertTrue(runtime.owner.management!!.canEdit)
                assertNull(runtime.owner.management!!.rowKey) // The actual Add Channels entry.
                // The previously rendered action must keep its old draft fence,
                // while the value-keyed UI consumer must receive the new action.
                heldBeforeEdit(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertEquals(edited, rig.home.state.value.draft)
                assertEntry("DraftChanged", "RESUMED")
                runtime.entry!!.invoke(); runtime.drain()
                assertNotNull(runtime.owner.selection)
                assertEntry("Opened", "RESUMED")
                assertEquals(emptyList<String>(), runtime.owner.selection!!.selectedChannelIds)
                selectInReverseOrder(runtime)
                runtime.owner.selection!!.onBack(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertEquals(edited, rig.home.state.value.draft)
                assertTrue(runtime.owner.management!!.canEdit)
                // Back discards only chooser edits. Reopening starts from the same
                // complete actor-owned configuration, not the directory display.
                runtime.entry!!.invoke(); runtime.drain()
                assertEquals(emptyList<String>(), runtime.owner.selection!!.selectedChannelIds)
                selectInReverseOrder(runtime)
                val heldSelection = runtime.owner.selection!!
                assertTrue(heldSelection.canUseSelection)
                heldSelection.onUseSelection(); runtime.drain()
                val staged = rig.home.state.value.draft!!
                assertNull(runtime.owner.selection)
                assertNotEquals(edited.id, staged.id)
                assertEquals(listOf(CH_SOURCE, CH_CHANNEL), (staged.channels as HomeChannelsChange.Set).channel_ids)
                assertEquals(edited.rows, staged.rows.filterNot { it.row_key == "channels" })
                assertEquals(edited.savedChannels, staged.savedChannels)
                heldSelection.onUseSelection(); runtime.drain()
                assertEquals(staged, rig.home.state.value.draft)
                rig.assertNoPersistence()
            }
        } finally { rig.close() }
    }

    @Test fun heldEntryExplainsLiveRejectionAndCannotAdoptChangedOrRetiredCaller() = runTest {
        val rig = Rig(this)
        try {
            rig.ready()
            Runtime(this, rig).use { runtime ->
                runtime.drain()
                val initial = rig.home.state.value.draft!!
                val activeEntry = runtime.owner.management!!
                assertTrue(activeEntry.canEdit)
                rig.lifecycle.registry.currentState = Lifecycle.State.STARTED
                activeEntry.onChoose(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertFalse(runtime.owner.management!!.canEdit)
                assertTrue(runtime.owner.message!!.contains("not active"))
                assertEntry("LifecycleInactive", "STARTED")
                assertEquals(initial, rig.home.state.value.draft)
                rig.lifecycle.registry.currentState = Lifecycle.State.RESUMED; runtime.drain()
                assertTrue(runtime.owner.management!!.canEdit)
                val authorityEntry = runtime.owner.management!!
                rig.authority = false
                authorityEntry.onChoose(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertTrue(runtime.owner.message!!.contains("access changed"))
                assertEntry("AuthorityChanged", "RESUMED")
                assertEquals(initial, rig.home.state.value.draft)
                rig.authority = true; runtime.drain()
                val oldDraftEntry = runtime.owner.management!!
                rig.home.editChoices(initial.rows.map { it.copy(pinned = false) }, initial.id).await()
                val replacement = rig.home.state.value.draft!!
                oldDraftEntry.onChoose(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertTrue(runtime.owner.message!!.contains("choices changed"))
                assertEntry("DraftChanged", "RESUMED")
                assertEquals(replacement, rig.home.state.value.draft)
                val directoryEntry = runtime.owner.management!!
                rig.channelAuthority = false
                directoryEntry.onChoose(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertFalse(runtime.owner.management!!.canEdit)
                assertTrue(runtime.owner.message!!.contains("unavailable"))
                assertEntry("DirectoryUnavailable", "RESUMED")
                rig.channelAuthority = true; runtime.drain()
                val retiredEntry = runtime.owner.management!!
                assertTrue(retiredEntry.canEdit)
                val reads = rig.channelsTransport.reads
                rig.visitKey++
                runtime.drain()
                retiredEntry.onChoose(); runtime.drain()
                assertNull(runtime.owner.selection)
                assertEquals(reads, rig.channelsTransport.reads)
                assertEquals(replacement, rig.home.state.value.draft)
                assertEntry("OwnerRetired", "RESUMED")
                // A new deliberate action remains usable after every rejected
                // stale callback; no automatic open, draft replacement or Save.
                runtime.entry!!.invoke(); runtime.drain()
                assertNotNull(runtime.owner.selection)
                assertEntry("Opened", "RESUMED")
                runtime.owner.selection!!.onBack(); runtime.drain()
                assertEquals(replacement, rig.home.state.value.draft)
                rig.assertNoPersistence()
            }
        } finally { rig.close() }
    }

    @Test fun entryRejectionEndsWithTheExistingManagementVisit() = runTest {
        val rig = Rig(this)
        try {
            rig.ready()
            Runtime(this, rig).use { runtime ->
                runtime.drain()
                val held = runtime.entry!!
                val first = rig.home.state.value.draft!!
                rig.home.editChoices(first.rows.map { it.copy(pinned = false) }, first.id).await()
                held(); runtime.drain()
                assertTrue(runtime.owner.message!!.contains("choices changed"))
                val edited = rig.home.state.value.draft!!
                assertEquals(HomeActionResult.Done, rig.home.discardDraft(edited.id).await())
                rig.managementVisible = false; runtime.drain()
                assertNull(runtime.owner.management)
                assertNull(runtime.owner.message)
                rig.managementVisible = true
                rig.home.beginChoices().await(); runtime.drain()
                assertNull(runtime.owner.message)
                assertTrue(runtime.owner.management!!.canEdit)
                runtime.entry!!.invoke(); runtime.drain()
                assertNotNull(runtime.owner.selection)
                runtime.owner.selection!!.onBack(); runtime.drain()
                rig.assertNoPersistence()
            }
        } finally { rig.close() }
    }

    private fun selectInReverseOrder(runtime: Runtime) {
        runtime.owner.selection!!.onSelected(CH_CHANNEL, true); runtime.drain()
        runtime.owner.selection!!.onSelected(CH_SOURCE, true); runtime.drain()
        runtime.owner.selection!!.onMove(CH_SOURCE, -1); runtime.drain()
        assertEquals(listOf(CH_SOURCE, CH_CHANNEL), runtime.owner.selection!!.selectedChannelIds)
    }
    private fun assertEntry(outcome: String, lifecycle: String) {
        val entries = ShadowLog.getLogsForTag("FerrexHomeChannelEntry").map { it.msg }
        assertEquals("stage=entry outcome=$outcome lifecycle=$lifecycle rendered_enabled=true",
            entries.last { it.startsWith("stage=entry ") })
    }
    private class OwnerLifecycle(initial: Lifecycle.State = Lifecycle.State.RESUMED) : LifecycleOwner {
        val registry = LifecycleRegistry.createUnsafe(this)
        override val lifecycle: Lifecycle get() = registry
        init { registry.currentState = initial }
    }
    private class Rig(scope: TestScope) {
        val lifecycle = OwnerLifecycle()
        var authority by mutableStateOf(true)
        var channelAuthority by mutableStateOf(true)
        var visitKey by mutableStateOf(0)
        var managementVisible by mutableStateOf(true)
        val binding = channelBinding()
        private val homeBinding = HomeBinding(binding.route, binding.policyRevision, binding.corpusRevision)
        val collectionBinding = CollectionAuthoringBinding(CollectionAuthority(binding.origin,
            binding.route.identity.accountId, binding.route.sessionKey, binding.route.grantKey, binding.route.epoch),
            LibraryIndexBinding(binding.route, binding.policyRevision, binding.corpusRevision))
        private val folder = Files.createTempDirectory("home-channel-selection-owner-")
        private val store = HomePendingStore(folder.resolve("home"))
        private var homeMutations = 0
        private val response = homeFixture(enrollment = HomeEnrollment.Configured).copy(
            schema_version = 2, server_id = binding.route.identity.serverId,
            authority = HomeAuthority(binding.policyRevision, binding.corpusRevision),
            row_sources = HomeRowSources(1, 34, 16, HomeChannelsCapability(1, 2, 2, 20)),
            channels_config_v1 = HomeChannelsConfigState.NotConfigured)
        val home = HomeController(object : HomeTransport {
            override suspend fun capabilities(binding: HomeBinding) = ApiResult.Success(
                HomeCapabilities(1, response.server_id, HomeServiceVersion(1, response.row_sources)))
            override suspend fun read(binding: HomeBinding) = ApiResult.Success(response)
            override suspend fun read(binding: HomeBinding, sourcesVersion: Int): ApiResult<HomeResponse> {
                assertEquals(2, sourcesVersion); return ApiResult.Success(response)
            }
            override suspend fun mutate(binding: HomeBinding, command: HomeCommand): ApiResult<HomeMutationResult> {
                homeMutations++; error("A chooser must never persist Home")
            }
        }, store, { authority && it == homeBinding }, { error("No authentication operation") },
            io = StandardTestDispatcher(scope.testScheduler))
        val channelsTransport = FakeChannelTransport()
        private val channelStore = MemoryChannelStore()
        private val channels = ChannelController(object : ChannelTransport by channelsTransport {
            override suspend fun list(binding: ChannelBinding, negotiation: ChannelNegotiation) = ChannelResult.Success(listOf(
                ChannelDocument.Personal(personalDefinition()),
                ChannelDocument.Personal(personalDefinition().copy(id = CH_SOURCE, title = "Second channel"))))
        }, channelStore, scope.backgroundScope, { channelAuthority && it == binding }, RecordingChannelEffects())
        val feature = ChannelFeatureAdapter(channels, object : ChannelSourceReader {
            override suspend fun read(binding: ChannelBinding, query: ChannelSourceQuery, refresh: Boolean): ChannelResult<ChannelSourcePage> =
                error("Home selection does not open source authoring")
        }, object : ChannelRuntimeFeaturePort {
            override val changes = emptyFlow<Unit>()
            override fun readState() = ChannelRuntimeReadState(false)
            override suspend fun nextTurn(expected: ChannelPlaybackContext): ApiResult<Unit> = error("No playback")
            override suspend fun switchChannel(expected: ChannelPlaybackContext, target: ChannelSwitchTarget): ApiResult<Unit> = error("No playback")
            override fun retryRefusedLaunch(expected: ChannelPlaybackContext) = false
        }, { _, _, _ -> null }, scope.backgroundScope, { 100 })
        init { ShadowLog.clear(); home.bind(homeBinding); channels.bind(binding) }
        suspend fun ready() { assertEquals(HomeActionResult.Done, home.load().await()); home.beginChoices().await() }
        fun liveHome() = home.admittedState(binding.origin, binding.route.identity.accountId, binding.route.sessionKey)
        fun assertNoPersistence() {
            assertEquals(0, homeMutations)
            assertTrue(store.read(homeBinding.scope) is HomeStored.Empty)
            assertTrue(channelsTransport.mutations.isEmpty()); assertTrue(channelStore.records.isEmpty())
        }
        suspend fun close() { home.close(); home.awaitClosed(); folder.toFile().deleteRecursively() }
    }
    private class Runtime(private val scope: TestScope, private val rig: Rig,
        registry: SaveableStateRegistry = SaveableStateRegistry(null) { true }, approvedEditor: Boolean = false,
        lifecycleOwner: OwnerLifecycle = rig.lifecycle) : AutoCloseable {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        lateinit var owner: PhoneHomeChannelSelectionOwner
        lateinit var management: PhoneHomeManagementBinding
        var authoring: PhoneApprovedAuthoringBinding? = null
        var entry: (() -> Unit)? = null
        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent {
                CompositionLocalProvider(LocalLifecycleOwner provides lifecycleOwner, LocalSaveableStateRegistry provides registry) {
                    val rendered = rig.home.state.collectAsState().value.let { rig.liveHome() }
                    val jobs = rememberCoroutineScope()
                    val currentManagement = if (approvedEditor) {
                        val collection = rememberPhoneCollectionLibrary(controller = null, binding = rig.collectionBinding,
                            collectionId = null, transport = null, resolver = null, libraries = emptyList(),
                            movieLibraries = emptyList(), seriesLibraries = emptyList(), cacheScope = null,
                            backdropSize = null, online = false, visible = false, viewCurrent = { false }, onConfirmed = {})
                        val ports = PhoneHomeActorPorts(rig.home::beginChoices,
                            { id, rows -> rig.home.editChoices(rows, id) },
                            { _, _, _, _, _ -> error("Save is outside this local chooser journey") }, rig.home::discardDraft,
                            { _, _, _ -> error("No copy") }, { error("No recovery") }, { _, _, _ -> error("No detach") })
                        authoring = rememberPhoneApprovedAuthoring(null, rig.collectionBinding, collection, rendered, ports,
                            rig::liveHome, { rig.authority }, null, { false }, { false }, { _, _ -> error("No collection Save") })
                        authoring!!.home
                    } else phoneHomeManagementBinding(rendered, rig::liveHome, { true },
                        edit = { id, rows -> jobs.launch { rig.home.editChoices(rows, id).await() } },
                        save = { _, _, _ -> error("Save is outside chooser entry") }, cancel = { error("Nested Back must not discard Home") })
                    currentManagement?.let { management = it }
                    owner = rememberPhoneHomeChannelSelection(rig.visitKey, rendered, rig::liveHome,
                        currentManagement.takeIf { rig.managementVisible }, rig.home, rig.feature, { rig.authority })
                    // Exercise the same value-keyed callback retention used by the
                    // production dialog, rather than invoking the fresh producer directly.
                    val actions = owner.management
                    entry = remember(actions) { actions?.onChoose }
                }
            }
        }
        fun drain() = repeat(4) {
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
