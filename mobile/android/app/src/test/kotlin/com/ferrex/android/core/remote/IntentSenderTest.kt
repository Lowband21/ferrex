package com.ferrex.android.core.remote
import com.ferrex.remote.core.*
import org.junit.Test
import org.junit.Assert.*
import java.util.UUID

class IntentSenderTest {
    private fun id()=UUID.randomUUID().toString()
    private val account=id()
    private val me=DeviceKey(account,id())
    private val to=DeviceKey(account,id())
    private var context=RemoteContext("server",account,1u,1u)
    private fun reconnected()=context.copy(connection=context.connection+1u).also { context=it }
    private fun play()=Intent.Play(to,Item(id(),Kind.VIDEO),From.Start,Mode.NOW,false)
    /** Times in these tests are milliseconds; the sender works in microseconds. */
    private fun sender(now: () -> Long,send: (ClientFrame) -> Boolean,consumed: (Uuid,IntentOutcome) -> Unit)=
        IntentSender({now()*1000},send,{context to me},{deviceState("test",true,false,0u,null)}) { id,outcome,state ->
            assertTrue("Rust writes the consumed receipt",state.lastIntents.any { it.intent.id==id && it.outcome==outcome })
            consumed(id,outcome)
        }
    @Test fun liveControllerEndsAfterHubRestartAndExpiredRetryWindow() {
        var now=0L; var online=true
        val sent=mutableListOf<ClientFrame>(); val terminal=mutableListOf<IntentOutcome>()
        val sender=sender({now},{if(online) { sent+=it; true } else false}) { _,value -> terminal+=value }
        val id=sender.submit(play())!!
        sender.status(id,Status.Confirm(id()))
        now=11_000; online=false; sender.reconnect(reconnected()); sender.tick(null)
        assertEquals(Status.Accepted,sender.view.value?.status)
        now=20_000; sender.tick(null)
        assertEquals(listOf(IntentOutcome.Failed(FailedReason.Timeout)),terminal)
        online=true; sender.reconnect(reconnected()); sender.status(id,Status.Done); sender.tick(null)
        assertEquals(1,terminal.size)
        assertTrue(sender.view.value?.status is Status.Failed)
        assertEquals(1,sent.size)
    }
    @Test fun actualLoadingUsesAbsoluteCapAndLateLoadingCannotRevive() {
        var now=0L; val outcomes=mutableListOf<IntentOutcome>()
        val sender=sender({now},{true}) { _,value -> outcomes+=value }
        val intent=play(); sender.submit(intent)
        val session=session(id(),1u,intent.item,Rendering.LOADING,PlaybackTimeline(id(),0u,0u,0))
        val roster=RosterSnapshot(id(),1u,listOf(Device(to,Presence.ONLINE,Caps(true,false),deviceState("test",true,false,0u,session),null,"desktop",null)))
        now=19_999; sender.tick(roster); now=20_000; sender.reconnect(reconnected()); sender.tick(null)
        assertTrue(outcomes.isEmpty())
        now=45_000; sender.tick(roster); assertEquals(1,outcomes.size)
        val another=sender({now},{true}) { _,value -> outcomes+=value }
        another.submit(intent); now=65_000; another.tick(roster)
        assertEquals(2,outcomes.size)
    }
    @Test fun confirmKeepsOriginalDeadlineEvenAfterRetryBudget() {
        var now=0L; val sent=mutableListOf<ClientFrame>(); val results=mutableListOf<IntentOutcome>()
        val sender=sender({now},{sent+=it; true}) { _,value -> results+=value }
        val id=sender.submit(play())!!; now=11_000; sender.status(id,Status.Confirm(id())); sender.confirm()
        assertEquals(2,sent.size)
        now=20_000; sender.tick(null); assertEquals(1,results.size)
    }
    @Test fun confirmAfterTheSubmissionBoundKeepsTheLoadingCap() {
        var now=0L; val sent=mutableListOf<ClientFrame>(); val outcomes=mutableListOf<IntentOutcome>()
        val sender=sender({now},{sent+=it; true}) { _,value -> outcomes+=value }
        val intent=play(); val id=sender.submit(intent)!!
        val session=session(id(),1u,intent.item,Rendering.LOADING,PlaybackTimeline(id(),0u,0u,0))
        val roster=RosterSnapshot(id(),1u,listOf(Device(to,Presence.ONLINE,Caps(true,false),deviceState("test",true,false,0u,session),null,"desktop",null)))
        now=5_000; sender.tick(roster)
        // Answered after the 20 s bound: the wait already holds the 45 s Loading cap.
        now=25_000; sender.status(id,Status.Confirm(id())); sender.confirm()
        assertTrue(((sent.last() as ClientFrame.Intent).intent as Intent.Play).replace)
        now=44_999; sender.tick(null); assertTrue(outcomes.isEmpty())
        now=45_000; sender.tick(null); assertEquals(listOf<IntentOutcome>(IntentOutcome.Failed(FailedReason.Timeout)),outcomes)
    }
    @Test fun moveFollowSurvivesConfirmFailureReconnectAndNewPlayClearsIt() {
        var now=0L
        val sender=sender({now},{true}) { _,_-> }
        val session=id()
        val move=sender.submit(Intent.Move(session,to,false))!!
        assertEquals(session,sender.followed)
        sender.status(move,Status.Confirm(id()))
        sender.reconnect(reconnected());assertEquals(session,sender.followed)
        sender.status(move,Status.Failed(FailedReason.Timeout))
        assertEquals(session,sender.followed)
        val play=sender.submit(play())!!
        assertNull(sender.followed)
        sender.status(move,Status.Done) // Late stale status never restores Move's session.
        assertNull(sender.followed)
        sender.status(play,Status.Done);assertNull(sender.followed)
    }

    @Test fun olderControlCompletionCannotReplaceCurrentMoveConfirmation() {
        val sent=mutableListOf<ClientFrame>()
        val outcomes=linkedMapOf<Uuid,IntentOutcome>()
        val sender=sender({0L},{sent+=it;true}) { id,outcome -> outcomes[id]=outcome }
        val session=id()
        val control=sender.submit(Intent.Control(session,Action.Pause))!!
        val move=sender.submit(Intent.Move(session,to,false))!!
        val confirm=Status.Confirm(id())
        sender.status(move,confirm)
        sender.status(control,Status.Done)
        assertEquals("an older control result cannot hide the current busy question",move,sender.view.value?.id)
        assertEquals(confirm,sender.view.value?.status)
        sender.confirm()
        val replacement=sent.last() as ClientFrame.Intent
        assertEquals(move,replacement.id)
        assertTrue((replacement.intent as Intent.Move).replace)
        sender.status(move,Status.Done)
        assertEquals(setOf(control,move),outcomes.keys)
    }
    @Test fun olderFailuresAreConsumedOnceWithoutReplacingOrCancellingTheCurrentMoveQuestion() {
        val sent=mutableListOf<ClientFrame>();val consumed=mutableListOf<Uuid>()
        val sender=sender({0L},{sent+=it;true}) { id,_->consumed+=id }
        val session=id();val control=sender.submit(Intent.Control(session,Action.Pause))!!
        val move=sender.submit(Intent.Move(session,to,false))!!
        val question=Status.Confirm(id());sender.status(move,question)
        sender.status(control,Status.Accepted);sender.status(control,Status.Failed(FailedReason.Timeout));sender.status(control,Status.Done)
        assertEquals(question,sender.view.value?.status);assertEquals(move,sender.view.value?.id)
        sender.cancel();sender.confirm();assertEquals(listOf(control,move),consumed)
        assertEquals(2,sent.size);assertEquals(move,sender.view.value?.id)
        assertEquals(Status.Failed(FailedReason.Superseded),sender.view.value?.status)
    }
    @Test fun aFailureDeliveredAtTheDeadlineKeepsItsReason() {
        var now=0L; val outcomes=mutableListOf<IntentOutcome>()
        val sender=sender({now},{true}) { _,value -> outcomes+=value }
        val id=sender.submit(Intent.Control(id(),Action.Play))!!
        now=4_999; repeat(100) { sender.tick(null) }
        assertTrue(outcomes.isEmpty())
        now=5_000; sender.status(id,Status.Failed(FailedReason.SessionGone))
        assertEquals("Rust keeps the hub's factual reason at the bound",listOf(IntentOutcome.Failed(FailedReason.SessionGone)),outcomes)
    }
}
