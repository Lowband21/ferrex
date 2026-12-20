@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.remote.*
import com.ferrex.remote.core.ChannelKind
import com.ferrex.remote.core.ChannelSession
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Kind
import com.ferrex.remote.core.PlaybackTimeline
import com.ferrex.remote.core.Rendering
import com.ferrex.presentation.ffi.queueWindow
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

class FollowedPlaybackQueueTest {
    private val second = "90000000-0000-0000-0000-000000000002"
    private fun pushed(personal: Boolean) = session(CH_SESSION,1u,Item(CH_MEDIA,Kind.VIDEO),Rendering.PLAYING,
        PlaybackTimeline(CH_OPERATION,0u,0u,1_000_000),channel=ChannelSession(CH_CHANNEL,
            if(personal) ChannelKind.PERSONAL else ChannelKind.FINITE,"Channel"))

    @Test fun coldFiniteAndPersonalOpenerRefreshesUnmountedRuntimeAndSameMediaCursor() = runTest {
        for(personal in listOf(false,true)) {
            val binding=channelBinding()
            val delegate=FakeChannelTransport()
            val entry=FiniteEntry(CH_OCCURRENCE,CollectionMediaId("episode",CH_MEDIA),"A1",1000,0,
                CollectionMediaId("series",CH_SOURCE))
            val entries=listOf(entry,entry.copy(occurrence_id=second,title="A2"))
            val preview=FiniteChannelPreview(CH_OPERATION,1,Long.MAX_VALUE,"hash",
                FinitePreviewRequest("Channel",CH_CHANNEL,source=FiniteSource.Manual(listOf(entry.source_media_id))),entries,emptyList())
            val definition=if(personal) ChannelDocument.Personal(personalDefinition()) else
                ChannelDocument.Finite(FiniteChannelDefinition(CH_CHANNEL,1,1,preview,false))
            val base=personalSession().let { value -> value.copy(ticket=null,current_turn=value.current_turn!!.copy(
                turn_length=TurnLength.EpisodeCount(2),items=listOf(value.current_turn!!.items[0],
                    value.current_turn!!.items[0].copy(occurrence_id=second,viewing_id=second,title="A2")))) }
            var document:ChannelSessionDocument=if(personal) ChannelSessionDocument.Personal(base) else
                ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION,CH_CHANNEL,2,
                    ChannelLineup(CH_TURN,1,"hash",entries),0,true,0,1000,FiniteSessionStatus.Playing))
            var sessionReads=0;var failRead=false
            val transport=object:ChannelTransport by delegate {
                override suspend fun definition(binding:ChannelBinding,channelId:String,negotiation:ChannelNegotiation)=ChannelResult.Success(definition)
                override suspend fun mode(binding:ChannelBinding,negotiation:ChannelNegotiation)=
                    ChannelResult.Success(ChannelModeResponse(ChannelMode(document.revision,CH_CHANNEL,CH_DEVICE,3),listOf(document)))
                override suspend fun session(binding:ChannelBinding,channelId:String,negotiation:ChannelNegotiation):ChannelResult<ChannelSessionDocument> {
                    sessionReads++;return if(failRead) ChannelResult.Failure(ChannelFailure("channel_temporarily_unavailable",503,ChannelDelivery.ReadOnly)) else ChannelResult.Success(document)
                }
            }
            val effects=RecordingChannelEffects()
            val controller=ChannelController(transport,MemoryChannelStore(),backgroundScope,{it==binding},effects)
            controller.bind(binding);runCurrent()
            val scene=controller.admittedState().scene
            val session=pushed(personal)
            val missing=followedPlaybackQueue(session,null,{null})
            assertTrue(missing.items.isEmpty());assertNull(missing.facts.currentKey)
            for (mismatch in listOf(
                session.copy(item = Item(second, Kind.VIDEO)),
                pushed(!personal),
                session.copy(channel = session.channel!!.copy(channelId = second)),
            )) {
                val crossed = followedPlaybackQueue(mismatch, null, { null }, definition to document)
                assertTrue(crossed.items.isEmpty())
                assertNull(crossed.facts.currentKey)
                assertFalse(queueWindow(crossed.facts, 0u, crossed.items).canNext)
            }
            val opened=refreshFollowedPlaybackQueue(controller,session) {null}
            assertEquals(CH_OCCURRENCE,opened.facts.currentKey)
            assertEquals(1,sessionReads)
            document=when(val value=document) {
                is ChannelSessionDocument.Finite -> ChannelSessionDocument.Finite(value.session.copy(revision=3,cursor=1,position_ms=0))
                is ChannelSessionDocument.Personal -> ChannelSessionDocument.Personal(value.session.copy(revision=3,item_index=1,position_ms=0))
            }
            val advanced=refreshFollowedPlaybackQueue(controller,session) {null}
            assertEquals(second,advanced.facts.currentKey)
            assertEquals(2,sessionReads)
            assertEquals(scene,controller.admittedState().scene)
            assertTrue(effects.playback.isEmpty());assertTrue(delegate.mutations.isEmpty())
            assertTrue(queueWindow(advanced.facts,0u,advanced.items).entries.all {it.locked})
            document=when(val value=document) {
                is ChannelSessionDocument.Finite -> ChannelSessionDocument.Finite(value.session.copy(revision=4,status=FiniteSessionStatus.NeedsAttention))
                is ChannelSessionDocument.Personal -> ChannelSessionDocument.Personal(value.session.copy(revision=4,status=PersonalSessionStatus.NeedsAttention))
            }
            val attention=refreshFollowedPlaybackQueue(controller,session) {null}
            val current=queueWindow(attention.facts,0u,attention.items).entries.single {it.isCurrent}
            assertEquals(second,current.item.key);assertTrue(current.locked)
            assertEquals(com.ferrex.presentation.core.QueueEntryStatus.NEEDS_ATTENTION,current.status)
            failRead=true
            val unavailable=refreshFollowedPlaybackQueue(controller,session) {null}
            assertTrue(unavailable.items.isEmpty());assertNull(unavailable.facts.currentKey)
            assertFalse(queueWindow(unavailable.facts,0u,unavailable.items).canNext)
            failRead=false
            val recovered=refreshFollowedPlaybackQueue(controller,session) {null}
            assertEquals(second,recovered.facts.currentKey)
            assertEquals(scene,controller.admittedState().scene)
            assertTrue(effects.playback.isEmpty());assertTrue(delegate.mutations.isEmpty())
        }
    }

    @Test fun hydratedRepeatedMediaProjectionSelectsPageContaining255Then256() {
        val session=pushed(false)
        val entries=(0..299).map { index -> FiniteEntry("90000000-0000-0000-0000-${index.toString().padStart(12,'0')}",
            CollectionMediaId("episode",CH_MEDIA),"Repeat $index",1000,0,CollectionMediaId("series",CH_SOURCE)) }
        for(cursor in listOf(255,256)) {
            val document=ChannelSessionDocument.Finite(FiniteChannelSession(CH_SESSION,CH_CHANNEL,2,
                ChannelLineup(CH_TURN,1,"hash",entries),cursor,true,500,1000,FiniteSessionStatus.Playing))
            val snapshot=followedPlaybackQueue(session,null,{null},null to document)
            val offset=followedQueueWindowOffset(snapshot)
            val queue=queueWindow(snapshot.facts,offset.toUInt(),snapshot.items.drop(offset).take(256))
            assertEquals(if(cursor==255) 0 else 256,offset)
            assertEquals(1,queue.entries.count {it.isCurrent})
            assertEquals(entries[cursor].occurrence_id,queue.entries.single {it.isCurrent}.item.key)
        }
    }

    @Test fun ordinaryMovieAndUnknownEmptyQueueRemainOneOffWhilePushedOrderIsPlayable() {
        val movie=pushed(false).copy(channel=null)
        for(display in listOf<com.ferrex.android.core.companion.CompanionDisplay?>(
            com.ferrex.android.core.companion.CompanionDisplay("A movie"),null)) {
            val snapshot=followedPlaybackQueue(movie,null,{display})
            val queue=queueWindow(snapshot.facts,0u,snapshot.items)
            assertEquals(com.ferrex.presentation.core.QueueSource.ONE_OFF,queue.facts.source)
            assertFalse(queue.canPrevious);assertFalse(queue.canNext);assertFalse(queue.canJump)
            assertTrue(queue.entries.single().locked)
        }
        val series=movie.copy(queue=listOf(Item(second,Kind.VIDEO)))
        val snapshot=followedPlaybackQueue(series,null,{null})
        val queue=queueWindow(snapshot.facts,0u,snapshot.items)
        assertEquals(com.ferrex.presentation.core.QueueSource.SERIES,queue.facts.source)
        assertTrue(queue.canNext);assertTrue(queue.canJump)
        assertEquals(second,queue.facts.next!!.mediaId)
    }

    @Test fun personalSkipTargetDiffersFromNaturalNextUntilLastItem() {
        val base=personalSession()
        val a1=base.current_turn!!.items[0].copy(title="A1")
        val a2=a1.copy(occurrence_id=second,viewing_id=second,title="A2")
        val b1=base.future.turns[0].items[0].copy(title="B1")
        val session=base.copy(ticket=null,current_turn=base.current_turn!!.copy(turn_length=TurnLength.EpisodeCount(2),items=listOf(a1,a2)),
            future=base.future.copy(turns=listOf(base.future.turns[0].copy(items=listOf(b1)))))
        for(index in 0..1) {
            val definition = ChannelDocument.Personal(personalDefinition())
            val current = listOf(a1, a2)[index]
            val doc = ChannelSessionDocument.Personal(session.copy(item_index = index))
            val local = channelPlaybackQueue(definition, doc, current.occurrence_id, canSkip = true)
            val titles = queueWindow(local.facts, 0u, local.items)
            assertTrue(titles.nextLabel.startsWith("Next:"))
            assertTrue(titles.nextLabel.endsWith(if (index == 0) "A2" else "B1"))
            assertEquals(titles.facts.next, titles.facts.upNext)

            val snapshot = followedPlaybackQueue(pushed(true), null, { null }, definition to doc)
            val queue = queueWindow(snapshot.facts, 0u, snapshot.items)
            assertTrue(queue.nextLabel.startsWith("Next turn:"));assertTrue(queue.nextLabel.endsWith("B1"))
            assertTrue(queue.upNextLabel.endsWith(if(index==0) "A2" else "B1"))
            assertTrue(queue.canNext);assertFalse(queue.canJump)
        }
        val replay = session.copy(current_turn = base.current_turn!!.copy(items = listOf(a1)), next_item = a2)
        val history = followedPlaybackQueue(pushed(true), null, { null }, null to ChannelSessionDocument.Personal(replay))
        assertFalse(queueWindow(history.facts, 0u, history.items).canNext)
        assertNull(history.facts.next)
        assertEquals("A2", history.facts.upNext?.title)
    }
}
