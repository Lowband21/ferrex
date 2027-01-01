package com.ferrex.android.ui.detail

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.SampleDetails
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import kotlinx.coroutines.CompletableDeferred
import org.junit.Assert.*
import org.junit.Test

/** Exercise the shared binding on both real detail surfaces during an automatic refresh. */
internal class FollowingCheck {
    private var reply = CompletableDeferred<ChannelResult<FollowingResponse>>()
    private val transport = FakeChannelTransport().apply {
        capability = capability.copy(personal_channels = capability.personal_channels!!.copy(follow = true))
        followingAnswer = { reply.await() }
        answer = { ChannelResult.Failure(ChannelFailure("channel_access_denied", 403, ChannelDelivery.Rejected, it.operationId)) }
    }
    val checks get() = transport.followingReads.size
    val writes get() = transport.mutations.size

    fun fail() {
        reply.complete(ChannelResult.Failure(ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.ReadOnly)))
        reply = CompletableDeferred()
    }

    fun succeed() {
        reply.complete(ChannelResult.Success(FollowingResponse(emptyList())))
        reply = CompletableDeferred()
    }

    @Composable fun control(detail: DetailLoadResult?): PhoneDetailFollow? {
        val scope = rememberCoroutineScope()
        val feature = remember { detailChannelFeature(scope, transport, SampleDetails.LIBRARY) }
        return rememberPhoneDetailFollow(feature, detail, 1, visible = true, online = true, showChannels = {}) { true }
    }
}

class PhoneSeriesFollowBindingTest {
    @Test fun aDefinitiveFollowFailureBelongsOnlyToTheSubmittingVisit() {
        val binding = channelBinding()
        val key = ChannelFollowOperationKey(binding, CH_OPERATION)
        val failure = ChannelFailure("channel_access_denied", 403, ChannelDelivery.Rejected, CH_OPERATION)
        val state = ChannelFeatureState(binding = binding, failure = failure)
        assertTrue(state.followRejection(key)!!.label.contains(failure.displayMessage))
        assertNull(state.followRejection(null))
        assertNull(state.followRejection(key.copy(operationId = CH_MEDIA)))
        assertNull(state.copy(binding = null).followRejection(key))
        assertNull(state.copy(sending = true).followRejection(key))
        assertNull(state.copy(failure = failure.copy(delivery = ChannelDelivery.ReadOnly)).followRejection(key))
    }

    @Test fun automaticFollowingChecksNeverReportAnIssueAndOnlyFailedReadsOfferRefresh() {
        val binding = channelBinding()
        val target = ChannelFollowTarget(com.ferrex.android.core.collections.CollectionMediaId("series", CH_MEDIA),
            CanonicalSeriesKey("tmdb", 999))
        val capabilities = channelCapabilities().let { it.copy(personal_channels = it.personal_channels!!.copy(follow = true)) }
        val failure = ChannelFailure("channel_transport_unavailable", null, ChannelDelivery.ReadOnly)
        // An unrelated failed board read also has no operation ID.
        val state = ChannelFeatureState(binding = binding, recoveryRestored = true, capabilities = capabilities, failure = failure)
        fun model(read: ChannelFollowingReadState) = channelFollowReadModel(state, read, target)
        var live = model(ChannelFollowingReadState())
        var visible = true
        var refreshes = 0
        fun control() = requireNotNull(phoneDetailFollowBinding(live, { visible }, { live }, false,
            { refreshes++ }, { _, _ -> error("A read cannot start a Follow") }, { error("No operation to retry") }))
            .also { assertNull(it.recovery) }
        assertFalse(control().enabled)
        val first = ChannelFollowingReadKey(binding, 1)
        repeat(3) { index ->
            val key = first.copy(generation = index + 1L)
            live = model(ChannelFollowingReadState(key, loading = true))
            assertNull(live.failure)
            assertFalse(control().enabled)
            control().onClick()
            live = model(ChannelFollowingReadState(key, failure = failure))
            val check = control()
            assertTrue(check.enabled)
            assertEquals("Check Following", check.label)
            visible = false
            check.onClick()
            visible = true
            check.onClick()
            live = model(ChannelFollowingReadState(key.copy(generation = key.generation + 1), loading = true))
            check.onClick()
        }
        assertEquals(3, refreshes)
        live = model(ChannelFollowingReadState(first.copy(generation = 4), fresh = true))
        assertTrue(control().enabled)
        assertEquals("Follow", control().label)
    }

    @Test fun openingFollowingUsesTheDisplayedMembershipWithoutStartingANewFollow() {
        val binding = channelBinding()
        val target = ChannelFollowTarget(com.ferrex.android.core.collections.CollectionMediaId("series", CH_MEDIA),
            CanonicalSeriesKey("tmdb", 999))
        val capabilities = channelCapabilities().let { it.copy(personal_channels = it.personal_channels!!.copy(follow = true)) }
        val state = ChannelFeatureState(binding = binding, recoveryRestored = true, capabilities = capabilities)
        val key = ChannelFollowingReadKey(binding, 8)
        val member = FollowingMember(target.canonicalSeriesKey, CH_CHANNEL, CH_SOURCE)
        val snapshot = ChannelFollowingReadState(key, listOf(member, member.copy(source_id = CH_OPERATION)), fresh = true)
        val original = channelFollowReadModel(state, snapshot, target)
        assertFalse(original.canFollow)
        assertEquals(CH_CHANNEL, original.followingChannel)
        var live = original
        var visible = true
        val opened = mutableListOf<String>()
        val control = requireNotNull(phoneDetailFollowBinding(original, { visible }, { live }, false,
            { error("unexpected refresh") }, { _, _ -> error("already a member") }, { error("unexpected retry") },
            open = { opened += it }))
        assertEquals("Open Following", control.label)
        assertTrue(control.enabled)
        live = channelFollowReadModel(state, snapshot.copy(fresh = false), target)
        assertNull(live.followingChannel)
        control.onClick()
        live = channelFollowReadModel(state.copy(sending = true), snapshot, target)
        assertNull(live.followingChannel)
        control.onClick()
        live = original.copy(readKey = key.copy(generation = 9))
        control.onClick()
        live = original.copy(followingChannel = CH_SOURCE)
        control.onClick()
        live = original
        visible = false
        control.onClick()
        assertTrue(opened.isEmpty())
        visible = true
        control.onClick()
        assertEquals(listOf(CH_CHANNEL), opened)
    }

    @Test fun loadedCanonicalSeriesAndOriginalReadOrRecoveryKeyCannotRetargetANewerVisit() {
        val initial = channelBinding()
        val library = "60000000-0000-0000-0000-000000000001"
        val binding = initial.copy(route = initial.route.copy(permittedLibraries = setOf(library)))
        val fixture = FerrexVisualQaFixtures.seriesDetailResult
        val series = fixture.detail.series.copy(id = "70000000-0000-0000-0000-000000000001", libraryId = library, tmdbId = 999)
        val detail = fixture.copy(route = fixture.route.copy(mediaId = series.id, libraryId = library), detail = fixture.detail.copy(series = series))
        val target = requireNotNull(phoneLoadedSeriesFollowTarget(detail, binding))
        assertEquals(CanonicalSeriesKey("tmdb", 999), target.canonicalSeriesKey)
        assertEquals(series.id, target.mediaId.id)
        assertNull(phoneLoadedSeriesFollowTarget(detail.copy(detail = detail.detail.copy(series = series.copy(tmdbId = null))), binding))
        assertNull(phoneLoadedSeriesFollowTarget(detail.copy(route = detail.route.copy(mediaId = "70000000-0000-0000-0000-000000000002")), binding))
        assertNull(phoneLoadedSeriesFollowTarget(detail, binding.copy(route = binding.route.copy(permittedLibraries = emptySet()))))
        assertNull(phoneLoadedSeriesFollowTarget(FerrexVisualQaFixtures.episodeDetailResult, binding))
        val original = ChannelFollowReadModel(target, ChannelFollowingReadKey(binding, 1), ChannelFollowMembership.NotFollowing, true, true)
        var live = original
        var visitCurrent = true
        val admitted = mutableListOf<Pair<ChannelFollowingReadKey, ChannelFollowTarget>>()
        val retried = mutableListOf<ChannelFollowOperationKey>()
        val controls = requireNotNull(phoneDetailFollowBinding(original, { visitCurrent }, { live }, false, {},
            { key, item -> admitted += key to item }, { retried += it }))
        live = original.copy(readKey = ChannelFollowingReadKey(binding, 2))
        controls.onClick(); assertTrue(admitted.isEmpty())
        live = original; visitCurrent = false // Even an equal reopened loaded Series cannot revive the old generation.
        controls.onClick(); assertTrue(admitted.isEmpty())
        visitCurrent = true; controls.onClick(); assertEquals(listOf(original.readKey to target), admitted)
        val operation = ChannelFollowOperationKey(binding, "80000000-0000-0000-0000-000000000001")
        val pending = original.copy(canFollow = false, recovery = operation, canRetryRecovery = true)
        live = pending
        val sending = requireNotNull(phoneDetailFollowBinding(pending, { visitCurrent }, { live }, true, {},
            { _, _ -> error("Already sending") }, { retried += it }))
        assertNull(sending.recovery)
        assertFalse(sending.enabled)
        sending.onClick()
        assertTrue(retried.isEmpty())
        val recovery = requireNotNull(phoneDetailFollowBinding(pending, { visitCurrent }, { live }, false, {},
            { _, _ -> error("Recovery must not start a new Follow") }, { retried += it })).recovery!!
        assertEquals("Retry Follow", recovery.actionLabel)
        live = pending.copy(recovery = operation.copy(operationId = "80000000-0000-0000-0000-000000000002"))
        recovery.onAction!!.invoke(); assertTrue(retried.isEmpty())
        live = pending; recovery.onAction!!.invoke(); assertEquals(listOf(operation), retried)
    }
}
