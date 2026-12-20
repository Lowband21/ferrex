package com.ferrex.android.ui.detail

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import org.junit.Assert.*
import org.junit.Test

class PhoneSeriesFollowBindingTest {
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
        val recovery = requireNotNull(phoneDetailFollowBinding(pending, { visitCurrent }, { live }, false, {},
            { _, _ -> error("Recovery must not start a new Follow") }, { retried += it })).recovery!!
        live = pending.copy(recovery = operation.copy(operationId = "80000000-0000-0000-0000-000000000002"))
        recovery.onAction!!.invoke(); assertTrue(retried.isEmpty())
        live = pending; recovery.onAction!!.invoke(); assertEquals(listOf(operation), retried)
    }
}
