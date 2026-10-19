package com.ferrex.android.ui.collections

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.home.HomeState
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Real collection/name owners, retained actor, saved registry and Compose's IME edit processor. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneCollectionEditorLifetimeTest {
    @Test fun movedMemberAndRenameCaretSurviveLeafReplacementAndRecreationThroughCancel() = runTest {
        val rig = Rig(this)
        rig.load(); runCurrent()
        val registry = SaveableStateRegistry(null) { true }
        var form: Form? = null
        val saved = runtime(registry, rig) { form = it }.use { runtime ->
            runtime.drain()
            form!!.library.onEditMembers(); runtime.drain()
            assertEquals(DALMATIANS, form!!.library.memberSelection!!.itemKey)
            rig.controller.move(rig.draft.id, DALMATIANS, 1); runtime.drain()
            assertEquals(listOf(STORK, DALMATIANS, NIMONA), rig.draft.plan.orderKeys)
            assertEquals(DALMATIANS, form!!.library.memberSelection!!.itemKey)
            form!!.approved.renameMembers(); runtime.drain()
            val input = requireNotNull(form!!.input)
            input.change(edit(input.value, SetSelectionCommand(input.value.text.length, input.value.text.length),
                CommitTextCommand(" R1 probe", 1)))
            runtime.drain()
            assertEquals(TITLE + " R1 probe", form!!.input!!.value.text)
            assertEquals(TITLE, rig.draft.title) // Rename is still local to its existing sheet owner.
            rig.leafVisible.value = false; runtime.drain()
            rig.geometry.value++
            rig.leafVisible.value = true; runtime.drain()
            assertEquals(DALMATIANS, form!!.leafTarget)
            registry.performSave()
        }
        form = null
        runtime(SaveableStateRegistry(saved) { true }, rig) { form = it }.use { runtime ->
            runtime.drain()
            assertEquals(DALMATIANS, form!!.leafTarget)
            assertEquals(listOf(STORK, DALMATIANS, NIMONA), rig.draft.plan.orderKeys)
            val input = requireNotNull(form!!.input)
            assertEquals(TextRange(input.value.text.length), input.value.selection)
            // The next IME commit has no tap, selection command or focus-to-end workaround.
            input.change(edit(input.value, CommitTextCommand("X", 1))); runtime.drain()
            assertEquals(TITLE + " R1 probeX", form!!.input!!.value.text)
            form!!.approved.name!!.cancel(); runtime.drain()
            assertNull(form!!.input)
            assertEquals(DALMATIANS, form!!.leafTarget)
            assertEquals(TITLE, rig.draft.title)
            assertEquals(listOf(STORK, DALMATIANS, NIMONA), rig.draft.plan.orderKeys)
            form!!.library.onCancelMembers(); runtime.drain()
            assertFalse(form!!.library.membersEditing)
            assertEquals(listOf(DALMATIANS, STORK, NIMONA), rig.draft.plan.orderKeys)
        }
        rig.controller.close()
    }

    @Test fun removedTargetsAndRetiredAuthorityCannotChangeTheCurrentMemberSelection() = runTest {
        val rig = Rig(this)
        rig.load(); runCurrent()
        var form: Form? = null
        runtime(SaveableStateRegistry(null) { true }, rig) { form = it }.use { runtime ->
            runtime.drain(); form!!.library.onEditMembers(); runtime.drain()
            val stale = requireNotNull(form!!.library.memberSelection)
            rig.controller.remove(rig.draft.id, DALMATIANS); runtime.drain()
            assertEquals(STORK, form!!.library.memberSelection!!.itemKey)
            stale.select(DALMATIANS); runtime.drain()
            assertEquals(STORK, form!!.library.memberSelection!!.itemKey)
            rig.controller.undo(rig.draft.id); runtime.drain()
            assertEquals(DALMATIANS, form!!.library.memberSelection!!.itemKey)
            rig.current.value = false
            form!!.library.memberSelection!!.select(NIMONA); runtime.drain()
            assertEquals(DALMATIANS, form!!.library.memberSelection!!.itemKey)
            rig.current.value = true
            rig.binding.value = binding("replacement-session")
            rig.load(); runtime.drain()
            assertFalse(form!!.library.membersEditing)
            form!!.library.onEditMembers(); runtime.drain()
            assertEquals(DALMATIANS, form!!.library.memberSelection!!.itemKey)
            stale.select(STORK); runtime.drain()
            assertEquals(DALMATIANS, form!!.library.memberSelection!!.itemKey)
            form!!.library.memberSelection!!.select(NIMONA); runtime.drain()
            assertEquals(NIMONA, form!!.library.memberSelection!!.itemKey)
        }
        rig.controller.close()
    }

    @Test fun rangeSelectionRestoresButANewNamingVisitAndRejectedTextKeepTheirOwner() = runTest {
        val rig = Rig(this)
        rig.load(); runCurrent()
        val registry = SaveableStateRegistry(null) { true }
        var form: Form? = null
        val saved = runtime(registry, rig) { form = it }.use { runtime ->
            runtime.drain(); form!!.library.onEditMembers(); runtime.drain()
            form!!.approved.renameMembers(); runtime.drain()
            form!!.input!!.change(form!!.input!!.value.copy(selection = TextRange(3, 12)))
            runtime.drain()
            registry.performSave()
        }
        runtime(SaveableStateRegistry(saved) { true }, rig) { form = it }.use { runtime ->
            runtime.drain()
            val oldInput = requireNotNull(form!!.input)
            val oldVisit = form!!.approved.name!!.visitId
            assertEquals(TextRange(3, 12), oldInput.value.selection)
            form!!.approved.name!!.cancel(); runtime.drain()
            form!!.approved.renameMembers(); runtime.drain()
            assertNotEquals(oldVisit, form!!.approved.name!!.visitId)
            assertEquals(TextRange(TITLE.length), form!!.input!!.value.selection)
            oldInput.change(edit(oldInput.value, CommitTextCommand("stale", 1))); runtime.drain()
            assertEquals(TITLE, form!!.input!!.value.text)
            val active = requireNotNull(form!!.input)
            active.change(TextFieldValue("x".repeat(4097), TextRange(4097))); runtime.drain()
            assertEquals(TITLE, form!!.input!!.value.text) // Existing owner rejects its byte limit.
            assertEquals(TITLE, rig.draft.title)
        }
        rig.controller.close()
    }

    private data class Form(val library: PhoneCollectionLibraryBinding,
        val approved: PhoneApprovedAuthoringBinding, val input: PhoneCollectionNameInput?, val leafTarget: String?)

    // Both Activity compositions enter through one callsite, as the production root does.
    private fun TestScope.runtime(registry: SaveableStateRegistry, rig: Rig, receive: (Form) -> Unit) =
        Runtime(this, registry) { Probe(rig, receive) }

    @Composable private fun Probe(rig: Rig, receive: (Form) -> Unit) {
        val binding = rig.binding.value
        val library = rememberPhoneCollectionLibrary(rig.controller, binding, COLLECTION, rig.index,
            null, emptyList(), emptyList(), emptyList(), null, null, false, true,
            { rig.current.value }, {}, allowMemberEditing = true)
        val approved = rememberPhoneApprovedAuthoring(rig.controller, binding, library, HomeState(), null,
            { null }, { rig.current.value }, null, { false }, { false }, { _, _ -> })
        val input = approved.name?.let { rememberPhoneCollectionNameInput(it.visitId, it.title, it.canEdit, it.change) }
        // The owner is retained while adaptive leaf content is removed/replaced.
        val target = if (rig.leafVisible.value) key(rig.geometry.value) { library.memberSelection?.itemKey } else null
        SideEffect { receive(Form(library, approved, input, target)) }
    }

    private class Rig(scope: TestScope) {
        val binding = mutableStateOf(binding())
        val current = mutableStateOf(true)
        val geometry = mutableStateOf(0)
        val leafVisible = mutableStateOf(true)
        val index = object : LibraryIndexTransport {
            override fun isCurrent(binding: LibraryIndexBinding) = current.value && binding == this@Rig.binding.value.index
            override suspend fun capabilities(binding: LibraryIndexBinding): LibraryIndexResult<LibraryIndexCapabilities> = error("No query negotiation expected")
            override suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogResponse> = error("No query read expected")
        }
        private val transport = object : CollectionAuthoringTransport {
            override fun isCurrent(binding: CollectionAuthoringBinding) = current.value && binding == this@Rig.binding.value
            override suspend fun capabilities(binding: CollectionAuthoringBinding) = CollectionAuthoringReply.Success(CollectionAuthoringCapabilities(1, atomic_edit_v1 = true, max_batch_edits = 512))
            override suspend fun definition(binding: CollectionAuthoringBinding, collectionId: String) = CollectionAuthoringReply.Success(snapshot(binding).state)
            override suspend fun members(binding: CollectionAuthoringBinding, collectionId: String) = CollectionAuthoringReply.Success(snapshot(binding))
            override suspend fun preview(binding: CollectionAuthoringBinding, input: JsonObject): CollectionAuthoringReply<CollectionBrowsePreview> = error("No preview expected")
            override suspend fun submit(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> = error("No Save expected")
            override suspend fun receipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> = error("No receipt expected")
            override suspend fun outcome(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> = error("No outcome expected")
            override suspend fun resolve(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> = error("No resolution expected")
        }
        private val journal = object : CollectionAuthoringJournal {
            override fun read(scope: CollectionAuthoringScope): CollectionAuthoringRecord? = null
            override fun pending(record: CollectionAuthoringRecord) = error("No journal write expected")
            override fun resolve(record: CollectionAuthoringRecord, resolution: CollectionAuthoringResolution) = error("No journal resolution expected")
        }
        val controller = CollectionAuthoringController(transport, journal, scope.backgroundScope, StandardTestDispatcher(scope.testScheduler))
        val draft get() = controller.state.value.draft as CollectionAuthoringDraft.Members
        fun load() { controller.bind(binding.value); controller.open(COLLECTION) }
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

    companion object {
        private const val DALMATIANS = "opaque-dalmatians"
        private const val STORK = "opaque-stork"
        private const val NIMONA = "opaque-nimona"
        private const val TITLE = "Synthetic adventure collection"
        private const val COLLECTION = "00000000-0000-4000-8000-000000000020"
        private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
        private fun binding(session: String = "session"): CollectionAuthoringBinding {
            val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
                session, "grant", 3, setOf(uuid(3))), 4, 5)
            return CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), session, "grant", 3), index)
        }
        private fun snapshot(binding: CollectionAuthoringBinding): CollectionEditableSnapshot {
            val definition = CollectionAuthoringDefinitionState(1, COLLECTION, 7, TITLE,
                definition = buildJsonObject { put("kind", "manual") }, authority = binding.observationAuthority)
            val items = listOf(DALMATIANS, STORK, NIMONA).mapIndexed { position, key ->
                CollectionEditableItem(key, position, title = key, availability = "unavailable")
            }
            val hash = collectionCanonicalHash(JsonArray(items.map { JsonArray(listOf(JsonPrimitive(it.item_key), JsonPrimitive(it.position))) }))
            return CollectionEditableSnapshot(1, definition, CollectionEditObservation(7, binding.observationAuthority,
                ordered_membership_hash = hash, member_count = items.size), items, true)
        }
        private fun edit(value: TextFieldValue, vararg commands: EditCommand): TextFieldValue {
            val processor = EditProcessor()
            processor.reset(value, null)
            return processor.apply(commands.toList())
        }
    }
}
