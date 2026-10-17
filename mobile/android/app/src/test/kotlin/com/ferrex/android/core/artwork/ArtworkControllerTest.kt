package com.ferrex.android.core.artwork

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.CollectionAuthority
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.runCurrent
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
        override suspend fun supported(authority: CollectionAuthority) = ApiResult.Success(supported)
        override suspend fun read(authority: CollectionAuthority, entity: ArtworkEntity) = ApiResult.Success(presentation)
        override suspend fun save(authority: CollectionAuthority, entity: ArtworkEntity, command: ArtworkCommand): ApiResult<ArtworkPresentation> { beforeSave(); requests += command; return result }
        override suspend fun upload(authority: CollectionAuthority, id: String, bytes: ByteArray, mime: String): ApiResult<ArtworkUpload> = error("unused")
        override suspend fun cancel(authority: CollectionAuthority, id: String): ApiResult<Unit> { canceled.complete(id); return ApiResult.Success(Unit) }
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
        owner.save();runCurrent();owner.save();owner.edit(ArtworkSlot.Poster,null);runCurrent()
        assertEquals(1,t.requests.size);assertTrue(j.draft!!.conflict)
        t.presentation=t.presentation.copy(revision=8);owner.reload();runCurrent()
        assertEquals(8,j.draft!!.command.expected_revision);assertFalse(j.draft!!.conflict)
    }
    @Test fun authorityLossAndJournalFailurePreventDispatch() = runTest {
        val t=Transport();val j=Journal();var current=true
        val owner=ArtworkController(authority,t,backgroundScope,j,{current});runCurrent();owner.open(entity,"QA");runCurrent()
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
