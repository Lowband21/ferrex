package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelPreviewExpiryTest {
    @Test fun theEditorAndSaveAcceptTheSameWindowForUnixSecondsAndMilliseconds() = runTest {
        val binding = channelBinding()
        val item = CollectionMediaId("movie", CH_MEDIA)
        val expiry = 1_797_763_200_000L
        val fixed = ChannelAuthoringDraft.Finite(FinitePreviewRequest("Coast", CH_CHANNEL, source = FiniteSource.Manual(listOf(item))))
        val personal = ChannelAuthoringDraft.Personal(PersonalPreviewRequest(draft = personalDraft()))
        val transport = object : ChannelTransport by FakeChannelTransport() {
            override suspend fun mutate(binding: ChannelBinding, mutation: ChannelMutation): ChannelResult<ChannelMutationValue> =
                kotlinx.coroutines.awaitCancellation()

            override suspend fun finitePreview(binding: ChannelBinding, request: FinitePreviewRequest) =
                ChannelResult.Success(FiniteChannelPreview(CH_OPERATION, 1, expiry / 1000, "hash", request,
                    listOf(FiniteEntry(CH_OCCURRENCE, item, "Coast", 6_000_000, 0, item)), emptyList()))

            override suspend fun personalPreview(binding: ChannelBinding, request: PersonalPreviewRequest, negotiation: ChannelNegotiation) =
                ChannelResult.Success(previewResult(binding, request).copy(expires_at = expiry))
        }
        for (draft in listOf(fixed, personal)) {
            var now = expiry - 1
            val controller = ChannelController(transport, MemoryChannelStore(), backgroundScope,
                { it == binding }, RecordingChannelEffects(), now = { now })
            controller.bind(binding)
            runCurrent()
            assertTrue(controller.beginAuthoring(draft))
            assertTrue(controller.preview())
            runCurrent()
            val state = controller.admittedState()
            assertEquals(expiry, state.preview?.expiresAtMillis)
            val form = ChannelAuthoringForm(ChannelFormKey(binding, 1, 1), null, draft, stagedScene = state.scene,
                stagedDraftRevision = state.draftRevision, stagedFormRevision = 1)
            fun canSave() = channelFeatureReadModel(state, form, emptyList(), ChannelRuntimeReadState(true),
                ChannelMediaIdentityResolver { _, _, _ -> null }, now).authoring!!.canSave
            assertTrue(canSave())
            now = expiry
            assertFalse(canSave())
            assertFalse(controller.save())
            assertNull(controller.admittedState().pending)
            now = expiry - 1
            assertTrue(controller.save())
            assertNotNull(controller.admittedState().pending)
        }
    }
}
