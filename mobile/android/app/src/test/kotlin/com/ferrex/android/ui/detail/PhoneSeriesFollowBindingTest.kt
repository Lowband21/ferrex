package com.ferrex.android.ui.detail

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import org.junit.Assert.*
import org.junit.Test

class PhoneSeriesFollowBindingTest {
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
        controls.onFollow(); assertTrue(admitted.isEmpty())
        live = original; visitCurrent = false // Even an equal reopened loaded Series cannot revive the old generation.
        controls.onFollow(); assertTrue(admitted.isEmpty())
        visitCurrent = true; controls.onFollow(); assertEquals(listOf(original.readKey to target), admitted)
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
