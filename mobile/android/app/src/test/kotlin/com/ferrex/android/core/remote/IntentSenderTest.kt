package com.ferrex.android.core.remote
import org.junit.Test
import org.junit.Assert.*
import java.util.UUID

class IntentSenderTest {
    private fun id()=Id(UUID.randomUUID().toString())
    private val to=DeviceKey(id(),id())
    private fun play()=Intent.Play(PlayIntent(to,Item(id(),Kind.Video),From.Start,Mode.Now,false))
    @Test fun liveControllerEndsAfterHubRestartAndExpiredRetryWindow() {
        var now=0L; var online=true
        val sent=mutableListOf<ClientFrame>(); val terminal=mutableListOf<IntentOutcome>()
        val sender=IntentSender({now},{if(online) { sent+=it; true } else false}) { _,value,_ -> terminal+=value }
        val id=sender.submit(play())!!
        sender.status(id,Status.Confirm(Confirm(id())))
        now=11_000; online=false; sender.reconnect(); sender.tick(null)
        assertEquals(Status.Accepted,sender.view.value?.status)
        now=20_000; sender.tick(null)
        assertEquals(listOf(IntentOutcome.Failed(Failed(FailedReason.Timeout))),terminal)
        online=true; sender.reconnect(); sender.status(id,Status.Done); sender.tick(null)
        assertEquals(1,terminal.size)
        assertTrue(sender.view.value?.status is Status.Failed)
        assertEquals(1,sent.size)
    }
    @Test fun actualLoadingUsesAbsoluteCapAndLateLoadingCannotRevive() {
        var now=0L; val outcomes=mutableListOf<IntentOutcome>()
        val sender=IntentSender({now},{true}) { _,value,_ -> outcomes+=value }
        val intent=play(); sender.submit(intent)
        val session=Session(id(),OwnerRev(1u),intent.value.item,Rendering.Loading,Timeline(id(),0u,0u,0))
        val roster=RosterPayload(id(),1u,listOf(Device(to,Presence.Online,Caps(true,false),DeviceState("test",true,false,0u,session))))
        now=19_999; sender.tick(roster); now=20_000; sender.reconnect(); sender.tick(null)
        assertTrue(outcomes.isEmpty())
        now=45_000; sender.tick(roster); assertEquals(1,outcomes.size)
        val another=IntentSender({now},{true}) { _,value,_ -> outcomes+=value }
        another.submit(intent); now=65_000; another.tick(roster)
        assertEquals(2,outcomes.size)
    }
    @Test fun confirmKeepsOriginalDeadlineEvenAfterRetryBudget() {
        var now=0L; val sent=mutableListOf<ClientFrame>(); val results=mutableListOf<IntentOutcome>()
        val sender=IntentSender({now},{sent+=it; true}) { _,value,_ -> results+=value }
        val id=sender.submit(play())!!; now=11_000; sender.status(id,Status.Confirm(Confirm(id()))); sender.confirm()
        assertEquals(2,sent.size)
        now=20_000; sender.tick(null); assertEquals(1,results.size)
    }
    @Test fun pausedAlignmentRequiresFreshStationaryNativeSamplesAndClockBound() {
        val clock=id(); val item=Item(id(),Kind.Video)
        val leader=Timeline(clock,100u,1000u,0)
        val sample=Session(id(),OwnerRev(1u),item,Rendering.Paused,leader,Role.Follower)
        val alignment=NativeAlignment()
        assertFalse(alignment.observe(leader,Rendering.Paused,sample,0))
        assertFalse(alignment.observe(leader,Rendering.Paused,sample,0))
        assertTrue(alignment.observe(leader,Rendering.Paused,sample.copy(timeline=leader.copy(anchor_us=200u)),0))
        assertFalse(alignment.observe(leader,Rendering.Paused,sample.copy(timeline=leader.copy(anchor_us=300u)),15_000))
    }    @Test fun moveFollowSurvivesConfirmFailureReconnectAndNewPlayClearsIt() {
        var now=0L
        val sender=IntentSender({now},{true}) { _,_,_-> }
        val session=id()
        val move=sender.submit(Intent.Move(MoveIntent(session,to,false)))!!
        assertEquals(session,sender.followed)
        sender.status(move,Status.Confirm(Confirm(id())))
        sender.reconnect();assertEquals(session,sender.followed)
        sender.status(move,Status.Failed(Failed(FailedReason.Timeout)))
        assertEquals(session,sender.followed)
        val play=sender.submit(play())!!
        assertNull(sender.followed)
        sender.status(move,Status.Done) // Late stale status never restores Move's session.
        assertNull(sender.followed)
        sender.status(play,Status.Done);assertNull(sender.followed)
    }

    @Test fun olderControlCompletionCannotReplaceCurrentMoveConfirmation() {
        val sent=mutableListOf<ClientFrame>()
        val outcomes=linkedMapOf<Id,IntentOutcome>()
        val sender=IntentSender({0L},{sent+=it;true}) { id,outcome,_ -> outcomes[id]=outcome }
        val session=id()
        val control=sender.submit(Intent.Control(Control(session,Action.Pause)))!!
        val move=sender.submit(Intent.Move(MoveIntent(session,to,false)))!!
        val confirm=Status.Confirm(Confirm(id()))
        sender.status(move,confirm)
        sender.status(control,Status.Done)
        assertEquals("an older control result cannot hide the current busy question",move,sender.view.value?.id)
        assertEquals(confirm,sender.view.value?.status)
        sender.confirm()
        val replacement=(sent.last() as ClientFrame.Intent).value
        assertEquals(move,replacement.id)
        assertTrue((replacement.intent as Intent.Move).value.replace)
        sender.status(move,Status.Done)
        assertEquals(setOf(control,move),outcomes.keys)
    }
    @Test fun olderFailuresAreConsumedOnceWithoutReplacingOrCancellingTheCurrentMoveQuestion() {
        val sent=mutableListOf<ClientFrame>();val consumed=mutableListOf<Id>()
        val sender=IntentSender({0L},{sent+=it;true}) { id,_,_->consumed+=id }
        val session=id();val control=sender.submit(Intent.Control(Control(session,Action.Pause)))!!
        val move=sender.submit(Intent.Move(MoveIntent(session,to,false)))!!
        val question=Status.Confirm(Confirm(id()));sender.status(move,question)
        sender.status(control,Status.Accepted);sender.status(control,Status.Failed(Failed(FailedReason.Timeout)));sender.status(control,Status.Done)
        assertEquals(question,sender.view.value?.status);assertEquals(move,sender.view.value?.id)
        sender.cancel();sender.confirm();assertEquals(listOf(control,move),consumed)
        assertEquals(2,sent.size);assertEquals(move,sender.view.value?.id)
        assertEquals(Status.Failed(Failed(FailedReason.Superseded)),sender.view.value?.status)
    }

}
