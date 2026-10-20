package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAuthority
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.serialization.encodeToString
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ArtworkControllerTest {
    private val authority = CollectionAuthority("https://qa.invalid", "qa", "session")
    private val entity = ArtworkEntity("collection", "636f6c6c-7361-7000-8000-000000000001")
    private class Journal : ArtworkJournal {
        var draft: ArtworkDraft? = null; var fail = false
        override fun load() = draft
        override fun save(draft: ArtworkDraft?) { if(fail) error("disk full"); this.draft = draft }
    }
    private class Transport : ArtworkTransport {
        var supported = true
        var presentation = ArtworkPresentation(3, ArtworkVariant("automatic", "automatic"), ArtworkVariant("cover", "uploaded", ArtworkCrop(100,200,5000,6000)))
        var result: ApiResult<ArtworkPresentation> = ApiResult.NetworkError("lost")
        val requests = mutableListOf<ArtworkCommand>()
        val canceled = CompletableDeferred<String>()
        var beforeSave: () -> Unit = {}
        val searches = mutableListOf<Pair<ArtworkSlot, String>>()
        val searchReplies = mutableListOf<CompletableDeferred<ApiResult<ArtworkCandidatePage>>>()
        override suspend fun candidates(authority: CollectionAuthority, slot: ArtworkSlot, query: String): ApiResult<ArtworkCandidatePage> {
            searches += slot to query
            return CompletableDeferred<ApiResult<ArtworkCandidatePage>>().also { searchReplies += it }.await()
        }
        override suspend fun supported(authority: CollectionAuthority) = ApiResult.Success(supported)
        override suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity) = ApiResult.Success(presentation)
        override suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand): ApiResult<ArtworkPresentation> { beforeSave(); requests += command; return result }
        override suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload> = error("unused")
        override suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit> { canceled.complete(id); return ApiResult.Success(Unit) }
    }
    private fun choice(title: String = "Cold QA", category: com.ferrex.android.core.image.BrowseImageCategory = com.ferrex.android.core.image.BrowseImageCategory.Poster) = ArtworkChoice(
        title, com.ferrex.android.core.image.ImageRequestKey(java.util.UUID.randomUUID().toString(), category),
        com.ferrex.android.core.search.SearchMediaId(com.ferrex.android.core.search.SearchMediaType.Series, java.util.UUID.randomUUID().toString()), java.util.UUID.randomUUID().toString())

    @Test fun freshAutomaticSelectedAndUploadedDraftsNeverDispatchRedundantSave() = runTest {
        for ((origin, caption) in listOf("automatic" to "Automatic", "selected" to "Selected image", "uploaded" to "Uploaded image")) {
            val t = Transport(); val j = Journal()
            t.presentation = ArtworkPresentation(17, poster = ArtworkVariant("saved", origin, ArtworkCrop(100,200,5000,6000),
                if(origin == "uploaded") ArtworkImageSource("attached_blob") else ArtworkImageSource("catalog", "poster")))
            val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
            owner.open(entity, "QA"); runCurrent(); val original = j.draft!!
            assertFalse(original.hasChanges()); assertFalse(original.canSave()); assertFalse(original.requiresDiscardConfirmation())
            assertEquals(caption, original.slotCaption(ArtworkSlot.Poster))
            // A new operation identity and response-only source metadata are not a new artwork choice.
            val identityOnly = original.copy(command = original.command.copy(command_id = java.util.UUID.randomUUID().toString(), expected_revision = 99),
                base = original.base.withoutImageSources())
            assertFalse(identityOnly.hasChanges()); assertFalse(identityOnly.canSave())
            owner.save(); runCurrent()
            assertTrue(t.requests.isEmpty()); assertEquals(original, j.draft); assertFalse(j.draft!!.pending)
            assertTrue(owner.dismiss()); assertNull(j.draft); assertFalse(t.canceled.isCompleted)
            owner.close()
        }
    }

    @Test fun automaticResetAndUndoFollowSavedIntentBeforeOneChangedSave() = runTest {
        for (origin in listOf("selected", "uploaded")) {
            val t = Transport(); val j = Journal()
            t.presentation = ArtworkPresentation(17, poster = ArtworkVariant("saved", origin, ArtworkCrop(100,200,5000,6000)))
            val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
            owner.open(entity, "QA"); runCurrent(); val original = j.draft!!
            owner.reset()
            assertTrue(j.draft!!.hasChanges()); assertTrue(j.draft!!.canSave()); assertTrue(j.draft!!.requiresDiscardConfirmation())
            assertEquals("Automatic after Save", j.draft!!.slotCaption(ArtworkSlot.Poster))
            assertEquals(original.command.command_id, j.draft!!.command.command_id); assertEquals(original.base, j.draft!!.base)
            owner.edit(ArtworkSlot.Poster, original.command.poster)
            assertFalse(j.draft!!.hasChanges()); assertFalse(j.draft!!.canSave()); assertFalse(j.draft!!.requiresDiscardConfirmation())
            assertEquals(if(origin == "uploaded") "Uploaded image" else "Selected image", j.draft!!.slotCaption(ArtworkSlot.Poster))
            owner.save(); runCurrent(); assertTrue(t.requests.isEmpty())
            owner.reset(); t.beforeSave = { assertTrue(j.draft!!.pending) }
            val saved = ArtworkPresentation(18, poster = ArtworkVariant("automatic", "automatic"))
            t.result = ApiResult.Success(saved)
            owner.save(); runCurrent()
            val sent = t.requests.single(); assertEquals(original.command.command_id, sent.command_id); assertEquals(17L, sent.expected_revision)
            assertNull(sent.poster); assertNull(sent.backdrop); assertNull(sent.thumbnail); assertNull(j.draft)
            t.presentation = saved; owner.open(entity, "QA"); runCurrent()
            assertFalse(j.draft!!.hasChanges()); assertFalse(j.draft!!.canSave())
            assertEquals("Automatic", j.draft!!.slotCaption(ArtworkSlot.Poster))
            owner.save(); runCurrent(); assertEquals(1, t.requests.size); owner.close()
        }
    }

    @Test fun recoveredUnchangedUnknownCommandStillRetriesExactBytesAndBlocksClose() = runTest {
        val t = Transport(); val j = Journal()
        val original = ArtworkDraft(entity, "QA", t.presentation, t.presentation.command(), pending = true)
        val bytes = artworkJson.encodeToString(original.command); j.draft = original
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        assertFalse(j.draft!!.hasChanges()); assertTrue(j.draft!!.canSave())
        assertEquals("Automatic · Save not confirmed", j.draft!!.slotCaption(ArtworkSlot.Poster))
        assertEquals("Uploaded image · Save not confirmed", j.draft!!.slotCaption(ArtworkSlot.Backdrop))
        assertFalse(owner.dismiss()); owner.reset(); assertEquals(original, j.draft)
        owner.save(); runCurrent(); assertEquals(bytes, artworkJson.encodeToString(t.requests.single())); assertTrue(j.draft!!.pending)
        owner.close()
        val restored = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        t.result = ApiResult.Success(t.presentation.copy(revision = 4)); restored.save(); runCurrent()
        assertEquals(listOf(bytes, bytes), t.requests.map { artworkJson.encodeToString(it) }); assertNull(j.draft)
    }

    @Test fun candidateSearchFindsUnloadedSourceWithoutChangingDraftUntilSelection() = runTest {
        val t = Transport(); val j = Journal()
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        owner.open(entity, "QA"); runCurrent()
        val original = j.draft!!
        val candidate = choice()
        owner.searchCandidates(ArtworkSlot.Poster, "Cold QA"); advanceTimeBy(251); runCurrent()
        assertEquals(listOf(ArtworkSlot.Poster to "Cold QA"), t.searches)
        t.searchReplies.single().complete(ApiResult.Success(ArtworkCandidatePage(listOf(candidate)))); runCurrent()
        assertEquals(original, j.draft)
        val serial = owner.state.value.search.serial
        assertFalse(owner.selectCandidate(serial, choice("Forged")))
        assertTrue(owner.selectCandidate(serial, candidate))
        assertEquals(candidate.key.iid, j.draft!!.command.poster!!.source.iid)
        assertEquals(original.command.backdrop, j.draft!!.command.backdrop)
        assertEquals(original.command.command_id, j.draft!!.command.command_id)
        assertEquals(original.base, j.draft!!.base)
        assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
    }

    @Test fun candidateSearchFencesABAQueriesSlotsEditorVisitsAndAuthorityLoss() = runTest {
        val t = Transport(); val j = Journal(); var current = true
        val owner = ArtworkController(authority, t, backgroundScope, j, { current }); runCurrent()
        owner.open(entity, "QA"); runCurrent(); val original = j.draft!!
        owner.searchCandidates(ArtworkSlot.Poster, "A"); advanceTimeBy(251); runCurrent()
        val oldSerial = owner.state.value.search.serial
        owner.searchCandidates(ArtworkSlot.Poster, "B"); advanceTimeBy(251); runCurrent()
        owner.searchCandidates(ArtworkSlot.Poster, "A"); advanceTimeBy(251); runCurrent()
        val old = choice("Old A"); val fresh = choice("New A")
        t.searchReplies[0].complete(ApiResult.Success(ArtworkCandidatePage(listOf(old))))
        t.searchReplies[1].complete(ApiResult.Success(ArtworkCandidatePage(listOf(old))))
        t.searchReplies[2].complete(ApiResult.Success(ArtworkCandidatePage(listOf(fresh)))); runCurrent()
        assertEquals(listOf(fresh), owner.state.value.search.choices)
        assertFalse(owner.selectCandidate(oldSerial, old))
        val activeSerial = owner.state.value.search.serial
        owner.searchCandidates(ArtworkSlot.Backdrop, "A"); advanceTimeBy(251); runCurrent()
        assertFalse(owner.selectCandidate(activeSerial, fresh))
        assertTrue(owner.dismiss()); owner.open(entity, "QA"); runCurrent()
        val replacement = j.draft!!; assertNotEquals(original.command.command_id, replacement.command.command_id)
        t.searchReplies[3].complete(ApiResult.Success(ArtworkCandidatePage(listOf(fresh)))); runCurrent()
        assertTrue(owner.state.value.search.choices.isEmpty()); assertEquals(replacement, j.draft)
        owner.searchCandidates(ArtworkSlot.Poster, "A"); advanceTimeBy(251); runCurrent()
        current = false
        t.searchReplies[4].complete(ApiResult.Success(ArtworkCandidatePage(listOf(fresh)))); runCurrent()
        assertTrue(owner.state.value.search.choices.isEmpty()); assertFalse(owner.state.value.search.loading)
        assertEquals(replacement, j.draft); assertTrue(t.requests.isEmpty())
    }

    @Test fun candidateSearchCannotRewriteRecoveredUnknownCommand() = runTest {
        val t = Transport(); val j = Journal()
        val original = ArtworkDraft(entity, "QA", t.presentation, t.presentation.command(), pending = true)
        j.draft = original
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        owner.searchCandidates(ArtworkSlot.Poster, "Cold QA"); advanceTimeBy(251); runCurrent()
        assertFalse(owner.selectCandidate(0, choice()))
        owner.clearCandidateSearch()
        assertEquals(original, j.draft)
        assertTrue(t.searches.isEmpty()); assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
    }
    @Test fun unchangedAndRevertedArtworkCloseWithoutDispatchOrDiscardedResources() = runTest {
        val t = Transport(); val j = Journal()
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        owner.open(entity, "QA"); runCurrent()
        val original = j.draft!!
        assertFalse(original.requiresDiscardConfirmation()) // Automatic null and uploaded-as-existing are canonical.
        val originalBackdrop = original.command.backdrop!!
        owner.edit(ArtworkSlot.Backdrop, originalBackdrop.copy(crop = ArtworkCrop(300, 400, 4000, 5000)))
        assertTrue(j.draft!!.requiresDiscardConfirmation())
        assertEquals(original.command.command_id, j.draft!!.command.command_id)
        owner.edit(ArtworkSlot.Backdrop, originalBackdrop)
        assertFalse(j.draft!!.requiresDiscardConfirmation())
        // Selecting the same automatic picture explicitly still changes the saved intent.
        owner.edit(ArtworkSlot.Poster, ArtworkOverride(ArtworkSource("existing", iid = t.presentation.poster!!.iid)))
        assertTrue(j.draft!!.requiresDiscardConfirmation()); assertTrue(j.draft!!.canSave())
        assertEquals("Selected image after Save", j.draft!!.slotCaption(ArtworkSlot.Poster))
        owner.edit(ArtworkSlot.Poster, null)
        assertFalse(j.draft!!.requiresDiscardConfirmation())
        assertTrue(owner.dismiss()); runCurrent()
        assertNull(j.draft); assertEquals(t.presentation, owner.state.value.presentations[entity])
        assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
    }
    @Test fun busyImportCannotRetireAnOtherwiseUnchangedDraft() = runTest {
        val t = Transport(); val j = Journal()
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        owner.open(entity, "QA"); runCurrent()
        val original = j.draft!!
        val copied = CompletableDeferred<Pair<String, String>?>()
        try {
            owner.importImage(ArtworkSlot.Poster) { copied.await() }; runCurrent()
            assertTrue(owner.state.value.busy); assertFalse(original.requiresDiscardConfirmation())
            assertFalse(owner.dismiss()); assertEquals(original, j.draft)
            assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
        } finally { copied.complete(null) }
        runCurrent()
        assertFalse(owner.state.value.busy); assertFalse(j.draft!!.requiresDiscardConfirmation())
        assertTrue(owner.dismiss()); assertNull(j.draft)
    }
    @Test fun closeUsesLatestEditsAndRejectsAReplacementEditorVisit() = runTest {
        val t = Transport(); val j = Journal()
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        owner.open(entity, "QA"); runCurrent()
        val rendered = j.draft!!
        assertFalse(rendered.requiresDiscardConfirmation())
        owner.edit(ArtworkSlot.Backdrop, rendered.command.backdrop!!.copy(crop = ArtworkCrop(300, 400, 4000, 5000)))
        val latest = owner.state.value.currentDraftForClose(rendered)!!
        assertTrue(latest.requiresDiscardConfirmation())
        assertEquals(rendered.command.command_id, latest.command.command_id)
        assertEquals(latest, j.draft); assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
        // After explicit discard/reopen, even the same entity is a different editor command.
        assertTrue(owner.dismiss()); owner.open(entity, "QA"); runCurrent()
        val replacement = j.draft!!
        assertNotEquals(rendered.command.command_id, replacement.command.command_id)
        assertNull(owner.state.value.currentDraftForClose(rendered)); assertEquals(replacement, j.draft)
        assertSame(replacement, owner.state.value.currentDraftForClose(replacement))
        assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
    }
    @Test fun recoveredStagesConflictAndUnknownCommandKeepTheirCloseProtections() = runTest {
        val t = Transport(); val j = Journal()
        val file = java.io.File.createTempFile("artwork-close-test-", ".png")
        try {
            val stage = ArtworkStage("unfinished", file.path, "image/png", ArtworkSlot.Poster)
            val unchanged = ArtworkDraft(entity, "QA", t.presentation, t.presentation.command())
            j.draft = unchanged.copy(stages = listOf(stage))
            val staged = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
            assertTrue(j.draft!!.requiresDiscardConfirmation())
            assertFalse(j.draft!!.canSave()); staged.save(); runCurrent()
            assertEquals(listOf(stage), j.draft!!.stages); assertTrue(file.exists()); assertFalse(t.canceled.isCompleted)
            staged.close()
            j.draft = unchanged.copy(conflict = true)
            val conflicted = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
            assertTrue(j.draft!!.requiresDiscardConfirmation()); assertEquals(unchanged.command, j.draft!!.command)
            assertFalse(j.draft!!.canSave()); conflicted.save(); runCurrent(); assertTrue(t.requests.isEmpty())
            conflicted.close()
            j.draft = unchanged.copy(pending = true)
            val pending = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
            val original = j.draft!!
            assertFalse(pending.dismiss()); assertEquals(original, j.draft)
            assertTrue(j.draft!!.pending); assertTrue(t.requests.isEmpty()); assertFalse(t.canceled.isCompleted)
        } finally { file.delete() }
    }
    @Test fun unknownOutcomeSurvivesOwnerRecreationAndReplaysExactCommand() = runTest {
        val t = Transport(); val j = Journal()
        val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
        owner.open(entity,"QA"); runCurrent()
        owner.edit(ArtworkSlot.Poster, ArtworkOverride(ArtworkSource("existing", iid="picked")))
        t.beforeSave = { assertTrue(j.draft!!.pending) }
        owner.save(); runCurrent()
        val original = t.requests.single()
        assertFalse(owner.dismiss()); owner.edit(ArtworkSlot.Poster,null)
        assertEquals(original,j.draft!!.command)
        owner.close()
        val restored = ArtworkController(authority,t,backgroundScope,j,{true});runCurrent()
        t.result=ApiResult.Success(t.presentation.copy(revision=4))
        restored.save();runCurrent()
        assertEquals(listOf(original, original), t.requests)
        assertNull(j.draft); assertEquals(4,restored.state.value.presentations[entity]!!.revision)
    }
    @Test fun conflictNeverRebasesOrReplaysTheChangedDraft() = runTest {
        val t=Transport();val j=Journal();t.result=ApiResult.HttpError(409,"conflict")
        val owner=ArtworkController(authority,t,backgroundScope,j,{true});runCurrent();owner.open(entity,"QA");runCurrent()
        owner.edit(ArtworkSlot.Poster, ArtworkOverride(ArtworkSource("existing", iid = "picked")))
        owner.save();runCurrent();owner.save();owner.edit(ArtworkSlot.Poster,null);runCurrent()
        assertEquals(1,t.requests.size);assertTrue(j.draft!!.conflict)
        t.presentation=t.presentation.copy(revision=8);owner.reload();runCurrent()
        assertEquals(8,j.draft!!.command.expected_revision);assertFalse(j.draft!!.conflict)
    }
    @Test fun authorityLossAndJournalFailurePreventDispatch() = runTest {
        val t=Transport();val j=Journal();var current=true
        val owner=ArtworkController(authority,t,backgroundScope,j,{current});runCurrent();owner.open(entity,"QA");runCurrent()
        owner.edit(ArtworkSlot.Poster, ArtworkOverride(ArtworkSource("existing", iid = "picked")))
        j.fail=true;owner.save();runCurrent();assertTrue(t.requests.isEmpty())
        j.fail=false;current=false;owner.save();runCurrent();assertTrue(t.requests.isEmpty())
    }
    @Test fun restoredUnknownCommandWaitsForAdvertisedCapability() = runTest {
        val t=Transport();val j=Journal()
        j.draft=ArtworkDraft(entity,"QA",t.presentation,t.presentation.command(),pending=true)
        t.supported=false
        val owner=ArtworkController(authority,t,backgroundScope,j,{true});runCurrent();owner.save();runCurrent()
        assertTrue(t.requests.isEmpty());assertNotNull(j.draft)
        t.supported=true;owner.checkAvailability();runCurrent();owner.save();runCurrent()
        assertEquals(j.draft!!.command,t.requests.single())
    }
    @Test fun discardRecoveredUnattachedStageCancelsItsExactUpload() = runTest {
        val t = Transport(); val j = Journal()
        val file = java.io.File.createTempFile("artwork-test-", ".png")
        try {
            val stage = ArtworkStage("upload-stage", file.path, "image/png", ArtworkSlot.Poster,
                ArtworkUpload("upload-stage", "uploaded", 1, 1, "2030-01-01T00:00:00Z"))
            j.draft = ArtworkDraft(entity, "QA", t.presentation, t.presentation.command().replacing(ArtworkSlot.Poster,
                ArtworkOverride(ArtworkSource("upload", upload_id = stage.id))), stages = listOf(stage))
            val owner = ArtworkController(authority, t, backgroundScope, j, { true }); runCurrent()
            assertTrue(owner.dismiss())
            assertNull(j.draft)
            assertEquals(stage.id, t.canceled.await())
            assertTrue(t.requests.isEmpty())
        } finally { file.delete() }
    }
    @Test fun preserveUploadedCropAndKeepAutomaticNullWithStrictSourceShape() {
        val command=Transport().presentation.command()
        assertNull(command.poster);assertEquals("existing",command.backdrop!!.source.kind)
        assertEquals(ArtworkCrop(100,200,5000,6000),command.backdrop.crop)
        val body=artworkJson.encodeToString(command)
        assertTrue(body.contains("\"poster\":null"));assertFalse(body.contains("upload_id"))
        assertEquals("2030-01-01T00:00:00Z",artworkJson.decodeFromString<ArtworkUpload>("""{"upload_id":"id","iid":"image","width":1,"height":1,"expires_at":"2030-01-01T00:00:00Z"}""").expires_at)
    }
}
