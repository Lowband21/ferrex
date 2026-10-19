package com.ferrex.android.ui.collections

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.artwork.*
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.collections.*
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneCollectionArtworkEntryTest {
    private class Journal : ArtworkJournal {
        var draft: ArtworkDraft? = null
        override fun load() = draft
        override fun save(draft: ArtworkDraft?) { this.draft = draft }
    }
    private class Transport : ArtworkTransport {
        val reads = mutableListOf<ArtworkEntity>()
        override suspend fun supported(authority: CollectionAuthority) = ApiResult.Success(true)
        override suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity): ApiResult<ArtworkPresentation> {
            reads += entity; return ApiResult.Success(ArtworkPresentation(0))
        }
        override suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand): ApiResult<ArtworkPresentation> = error("No Save expected")
        override suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload> = error("No upload expected")
        override suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit> = error("No cleanup expected")
    }
    private class Rig(scope: CoroutineScope) {
        val binding = binding()
        val a = definition(binding, 10)
        val b = definition(binding, 11, "query")
        var inspection: CollectionInspection? = inspect(a, "visit-a1")
        var authorityCurrent = true
        var authoring = CollectionAuthoringState(binding = binding, generation = 1, definition = a,
            draft = CollectionAuthoringDraft.Members(uuid(20), plan(a)))
        val transport = Transport()
        val journal = Journal()
        val artwork = ArtworkController(binding.authority, transport, scope, journal, { true })

        fun entry(): PhoneCollectionArtworkEntry? {
            val rendered = inspection
            // Same originating collection/navigation identity captured by Root's viewCurrent callback.
            val visitCurrent = {
                rendered != null && inspection?.collectionId == rendered.collectionId &&
                    inspection?.navigationId == rendered.navigationId
            }
            return phoneCollectionArtworkEntry(binding, rendered?.collectionId, authoring, { authoring },
                { authorityCurrent }, visitCurrent)
        }
        fun click(entry: PhoneCollectionArtworkEntry) = entry.open {
            artwork.open(ArtworkEntity("collection", entry.definition.collection_id), entry.definition.title)
        }
    }

    @Test fun retainedActorCannotOpenArtworkFromDirectoryOrADifferentInspection() = runTest {
        val rig = Rig(backgroundScope); runCurrent()
        val stale = requireNotNull(rig.entry())
        val retained = rig.authoring
        rig.inspection = null
        assertNull(rig.entry()); rig.click(stale); runCurrent()
        assertTrue(rig.transport.reads.isEmpty()); assertNull(rig.journal.draft)
        assertSame(retained, rig.authoring); assertNotNull(rig.authoring.draft)

        rig.inspection = inspect(rig.b, "visit-b") // A is retained while B's read has not arrived.
        assertNull(rig.entry()); rig.click(stale); runCurrent()
        assertTrue(rig.transport.reads.isEmpty())
        rig.authoring = rig.authoring.copy(definition = rig.b, draft = null)
        rig.click(stale); runCurrent(); assertTrue(rig.transport.reads.isEmpty())
        rig.click(requireNotNull(rig.entry())); runCurrent()
        assertEquals(listOf(ArtworkEntity("collection", rig.b.collection_id)), rig.transport.reads)
        assertEquals(rig.b.collection_id, rig.journal.draft!!.entity.id)
    }

    @Test fun oldVisitCannotAdoptAReenteredEqualDefinition() = runTest {
        val rig = Rig(backgroundScope); runCurrent()
        val oldVisit = requireNotNull(rig.entry())
        val retained = rig.authoring
        rig.inspection = null
        rig.inspection = inspect(rig.a, "visit-a2")
        assertSame(retained, rig.authoring) // Only the originating navigation identity changed.
        rig.click(oldVisit); runCurrent()
        assertTrue(rig.transport.reads.isEmpty()); assertNull(rig.journal.draft)
        rig.click(requireNotNull(rig.entry())); runCurrent()
        assertEquals(listOf(ArtworkEntity("collection", rig.a.collection_id)), rig.transport.reads)
        assertEquals(rig.a.collection_id, rig.journal.draft!!.entity.id)
    }

    @Test fun currentRouteStillRejectsChangedActorAuthorityAndProtectedRecovery() = runTest {
        val changes: List<(Rig) -> Unit> = listOf(
            { it.authorityCurrent = false },
            { it.authoring = it.authoring.copy(binding = binding("replacement")) },
            { it.authoring = it.authoring.copy(generation = 2) },
            { it.authoring = it.authoring.copy(definition = it.a.copy(definition_revision = 2)) },
            { it.authoring = it.authoring.copy(busy = true) },
            { it.authoring = it.authoring.copy(storageBlocked = true) },
            { it.authoring = it.authoring.copy(draftNeedsReload = true) },
            { rig ->
                val command = plan(rig.a).copy(title = "Pending rename").command(
                    CollectionAuthoringCapabilities(1, atomic_edit_v1 = true, max_batch_edits = 512), uuid(30))
                rig.authoring = rig.authoring.copy(pending = CollectionAuthoringRecord.pending(rig.binding.scope, command))
            },
        )
        for (change in changes) {
            val rig = Rig(backgroundScope); runCurrent()
            val entry = requireNotNull(rig.entry()); change(rig)
            val retained = rig.authoring
            rig.click(entry); runCurrent()
            assertTrue(rig.transport.reads.isEmpty()); assertNull(rig.journal.draft)
            assertSame(retained, rig.authoring)
            rig.inspection = null; assertNull(rig.entry())
            assertSame(retained, rig.authoring)
        }
    }

    companion object {
        private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
        private fun binding(session: String = "session"): CollectionAuthoringBinding {
            val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
                session, "grant", 3, setOf(uuid(3))), 4, 5)
            return CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), session, "grant", 3), index)
        }
        private fun definition(binding: CollectionAuthoringBinding, n: Int, kind: String = "manual") =
            CollectionAuthoringDefinitionState(1, uuid(n), 0, "Collection $n", definition = buildJsonObject { put("kind", kind) },
                authority = binding.observationAuthority)
        private fun inspect(definition: CollectionAuthoringDefinitionState, visit: String) =
            CollectionInspection(visit, definition.collection_id, definition.title, CollectionCaller(null, "collections"), loading = false)
        private fun plan(definition: CollectionAuthoringDefinitionState) = CollectionEditPlan(CollectionEditableSnapshot(1, definition,
            CollectionEditObservation(definition.definition_revision, definition.authority,
                ordered_membership_hash = collectionCanonicalHash(JsonArray(emptyList())), member_count = 0), emptyList(), true))
    }
}
