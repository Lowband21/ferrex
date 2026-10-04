package com.ferrex.android.core.handoff

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.PlaybackRouteContract
import org.junit.Assert.*
import org.junit.Test

class HandoffStudyModelsTest {
    private val authority = HandoffAuthority("https://selected.invalid", "account", "auth-1")
    private val fence = RoomFence("living", "room-session", 4, "now")
    private val room = SelectedRoom(authority, "Living room", fence)
    private val route = PlaybackRouteContract("file", "movie", BrowseMediaType.Movie, 113.0, false, "detail/movie")
    private val queue = listOf(AcceptedProgramEntry("a", route, "A"), AcceptedProgramEntry("b", route, "B"))
    private val snapshot = ViewingSessionSnapshot("moving", 3, route, 113000, queue, ChannelViewingPosition("channel", ChannelTime.Broadcast, 7, "now", 113000, 1000000, 45000))
    private fun request(payload: HandoffPayload = HandoffPayload.MovingSession(snapshot, "phone"), reverse: Boolean = false) = HandoffRequest("one-command", authority, fence, if (reverse) HandoffDestination.Phone("phone") else HandoffDestination.Room(room), if (reverse) HandoffPayload.MovingSession(snapshot.copy(sessionId = fence.sessionId, revision = fence.revision), fence.roomId) else payload)
    private fun observation(request: HandoffRequest, result: DestinationResult = DestinationResult.Playing) = DestinationObservation(request.commandId, request.authority, request.observedRoom, request.destination, request.payload, result)
    @Test fun unknownReadbackKeepsIdentityAndSourceUntilMatchingPlayback() {
        val r = request(); val unknown = HandoffOperation(r).responseLost()
        assertEquals("one-command", unknown.readbackCommandId); assertFalse(unknown.mayStopSourcePlayback)
        assertFalse(unknown.observe(observation(r).copy(commandId = "another-command")).mayStopSourcePlayback)
        assertFalse(unknown.observe(observation(r).copy(destination = HandoffDestination.Phone("other"))).mayStopSourcePlayback)
        assertFalse(unknown.observe(observation(r).copy(acceptedPayload = HandoffPayload.MovingSession(snapshot.copy(positionMs = 0), "phone"))).mayStopSourcePlayback)
        assertTrue(unknown.observe(observation(r)).mayStopSourcePlayback)
    }
    @Test fun staleRoomNeedsFreshReviewEvenIfLateOldAckArrives() {
        val r = request(); val stale = HandoffOperation(r).targetChanged(fence.copy(revision = 5))
        assertEquals(HandoffPhase.NeedsReview, stale.observe(observation(r)).phase)
        assertFalse(stale.mayStopSourcePlayback)
        assertEquals(r, stale.request)
    }
    @Test fun accountAndAuthSessionAreFenced() {
        val r = request(); val op = HandoffOperation(r)
        assertFalse(op.observe(observation(r).copy(authority = authority.copy(authSession = "auth-2"))).mayStopSourcePlayback)
        assertFalse(op.observe(observation(r).copy(acceptedFence = fence.copy(currentOccurrenceId = "changed"))).mayStopSourcePlayback)
    }
    @Test fun queueAckDoesNotEstablishPlaybackOrStopPhone() {
        val r = request(HandoffPayload.Browsed(route, "Movie", SendTiming.Next)); val op = HandoffOperation(r)
        assertEquals(HandoffPhase.Unknown, op.observe(observation(r)).phase)
        val queued = op.observe(observation(r, DestinationResult.Queued))
        assertEquals(HandoffPhase.Confirmed, queued.phase); assertFalse(queued.mayStopSourcePlayback)
        assertFalse(HandoffOperation(request()).observe(observation(request(), DestinationResult.Queued)).mayStopSourcePlayback)
    }
    @Test fun nextInsertsImmediatelyAfterCurrentAndPreservesPriorQueue() {
        val next = AcceptedProgramEntry("new", route, "New")
        assertEquals(listOf("new", "a", "b"), previewNextQueue(next, queue).map { it.occurrenceId })
        assertEquals(listOf("a", "b"), queue.map { it.occurrenceId })
    }
    @Test fun reverseCannotMoveAnUnrelatedSessionWithSameMovie() {
        assertThrows(IllegalArgumentException::class.java) {
            HandoffRequest("wrong", authority, fence, HandoffDestination.Phone("phone"), HandoffPayload.MovingSession(snapshot, fence.roomId))
        }
    }
    @Test fun reverseCarriesWholeChannelSessionIncludingLagAndQueue() {
        val r = request(reverse = true); val accepted = HandoffOperation(r).observe(observation(r))
        assertTrue(accepted.mayStopSourcePlayback)
        val moving = accepted.request.payload as HandoffPayload.MovingSession
        assertEquals(45000L, moving.snapshot.channel!!.behindLiveMs)
        assertEquals(queue, moving.snapshot.acceptedQueue)
        assertEquals(113000L, moving.snapshot.positionMs)
    }
}
