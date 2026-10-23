package com.ferrex.android.core.remote

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import java.util.UUID

@OptIn(ExperimentalCoroutinesApi::class)
class RemoteAdapterCancellationTest {
    private val dispatcher=StandardTestDispatcher()
    private fun id()=Id(UUID.randomUUID().toString())
    private val boot=id()
    private fun route(item: Item)=PlaybackRouteContract(item.id.value,item.id.value,BrowseMediaType.Movie,0.0,false,"synthetic")
    private val made=mutableListOf<FakePlayer>()
    private val hosts=mutableListOf<PlaybackSessionHost>()
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun close() { hosts.forEach { it.close() }; Dispatchers.resetMain() }
    private fun host(scope: CoroutineScope,gate: CompletableDeferred<Unit>?=null)=PlaybackSessionHost(
        bind={ route -> BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},preparationSource=PlaybackPreparationSource {
            if(gate!=null) withContext(NonCancellable) { gate.await() }
            ApiResult.Success(PreparedPlayback(route,"https://example.test/synthetic",0,60))
        }) },changes=MutableStateFlow(Unit),makePlayer={FakePlayer().also(made::add)},ownerScope=scope,
    ).also(hosts::add)
    private fun adapter(host: PlaybackSessionHost,scope: CoroutineScope,resolve: suspend (Item)->PlaybackRouteContract?)=
        RemoteAdapter(host,scope,RemoteClock(),{boot},{1L},resolve,{}, {_,_->},DeviceState("fixture",true,false,1_000_000u,null))
    private fun load(session: Id,item: Item,role: Role)=CommandPayload(id(),null,
        CommandBody.Load(Load(session,OwnerRev(1u),item,From.Start,if(role==Role.Follower) Start.Prepare else Start.Playing,emptyList(),role)))
    @Test fun fifoDiscardThenReplacementRejectsOldUncancellableMetadataCompletion()=runTest(dispatcher) {
        val old=Item(id(),Kind.Video);val next=Item(id(),Kind.Video);val session=id()
        val gate=CompletableDeferred<Unit>();val host=host(backgroundScope)
        val adapter=adapter(host,backgroundScope) { item -> if(item==old) withContext(NonCancellable) { gate.await() }; route(item) }
        adapter.command(load(session,old,Role.Follower));runCurrent()
        adapter.command(CommandPayload(id(),null,CommandBody.Discard(Discard(session,old))))
        adapter.command(load(session,next,Role.Follower));runCurrent()
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
        val launch=host.launchId
        gate.complete(Unit);runCurrent()
        assertEquals(launch,host.launchId)
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
        assertEquals(1,made.size)
    }
    @Test fun linkLossCancelsOrdinaryPreparationAfterLaunchJobAlreadyReturned()=runTest(dispatcher) {
        val gate=CompletableDeferred<Unit>();val host=host(backgroundScope,gate)
        val adapter=adapter(host,backgroundScope) { route(it) }
        adapter.command(load(id(),Item(id(),Kind.Video),Role.Leader));runCurrent()
        assertNotNull(host.activeRoute)
        assertEquals(0,made.single().preparations)
        adapter.cancelUnpromoted()
        assertNull(host.activeRoute)
        gate.complete(Unit);runCurrent()
        assertEquals(0,made.single().preparations)
        assertEquals(1,made.single().releases)
    }
    @Test fun nativeLoadBeyondIntentCapCannotBlockReplacementLoad()=runTest(dispatcher) {
        // The hub has already ended the old intent by its absolute45s cap.
        // Native preparation never completes; the app and link remain alive.
        val gate=CompletableDeferred<Unit>()
        val host=host(backgroundScope,gate)
        val old=Item(id(),Kind.Video)
        val next=Item(id(),Kind.Video)
        val adapter=RemoteAdapter(host,backgroundScope,RemoteClock(),{boot},
            { testScheduler.currentTime * 1000 },{ route(it) },{}, {_,_->},
            DeviceState("fixture",true,false,1_000_000u,null))
        try {
            adapter.command(load(id(),old,Role.Leader))
            runCurrent()
            assertEquals(old.id.value,host.activeRoute?.logicalMediaId)
            advanceTimeBy(46_000)
            adapter.sample(null)
            adapter.command(load(id(),next,Role.Leader))
            runCurrent()
            assertEquals("expired native work cannot retain the receiver",next.id.value,host.activeRoute?.logicalMediaId)
        } finally {
            gate.complete(Unit)
            runCurrent()
        }
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
    }
    @Test fun releasePreviouslyWithoutRendererAppliesAfterLateLoad()=runTest(dispatcher) {
        val host=host(backgroundScope)
        val adapter=RemoteAdapter(host,backgroundScope,RemoteClock(),{boot},{testScheduler.currentTime*1000},{route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null))
        val session=id()
        val release=CommandPayload(id(),null,CommandBody.Release(Release(session,OwnerRev(2u))))
        adapter.command(release)
        assertNull(host.activeRoute)
        adapter.command(load(session,Item(id(),Kind.Video),Role.Leader))
        runCurrent()
        assertNotNull(host.activeRoute)
        advanceTimeBy(60_000)
        adapter.command(release)
        assertNull("an absolute Release must apply to a later matching renderer",host.activeRoute)
    }
    @Test fun staleAdoptCannotDemoteAndNoopReleaseCannotReleaseNewerLeader()=runTest(dispatcher) {
        val host=host(backgroundScope); val session=id(); val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also { it.observe(boot,0,0,0,0) }
        var at=0L
        val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},
            DeviceState("fixture",true,false,1_000_000u,null), sampleFacts={
                OrdinaryPlaybackFacts(host.launchId,item.id.value,at,at,0,0,false,true,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.Follower)); runCurrent(); at=1; adapter.sample(null)
        val adopt=CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(5u),item)))
        adapter.command(adopt); at=2; adapter.sample(null)
        assertEquals(OwnerRev(5u),adapter.state.session?.owner_rev)
        adapter.command(CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(2u),item))))
        at=3; adapter.sample(null)
        assertEquals(OwnerRev(5u),adapter.state.session?.owner_rev)
        assertTrue(results.last().second is CommandResult.Err)
        adapter.command(CommandPayload(id(),null,CommandBody.Release(Release(session,OwnerRev(3u)))))
        assertNotNull(host.activeRoute)
        val launch=host.launchId
        adapter.command(CommandPayload(id(),null,CommandBody.Discard(Discard(session,item))))
        adapter.cancelUnpromoted() // Failed/lost shared handoff cannot stop a source Leader.
        assertEquals(launch,host.launchId);assertNotNull(host.activeRoute)
    }
    @Test fun unobservedControlAndQueuedTimeCannotBlockReplacementOrRestartBound()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also { it.observe(boot,0,0,0,0) }; var at=0L; var playing=true
        val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},
            DeviceState("fixture",true,false,1_000_000u,null),sampleFacts=facts@{
                val active=host.activeRoute ?: return@facts null
                OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,playing,!playing,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.Leader));runCurrent();at=1;adapter.sample(null)
        val control=CommandPayload(id(),null,CommandBody.Control(Control(session,Action.Pause)))
        adapter.command(control) // Native observation stays Playing, e.g. later local Play.
        val next=Item(id(),Kind.Video);val replacement=load(id(),next,Role.Leader)
        at=2;adapter.command(replacement)
        at=4_999_999;adapter.command(control) // duplicate cannot restart first arrival
        at=5_000_002;adapter.sample(null);runCurrent()
        assertTrue(results.any { it.first.id==control.id && it.second is CommandResult.Err })
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
        at=20_000_003;adapter.command(replacement);adapter.sample(null);runCurrent()
        assertNull(host.activeRoute)
    }
    private class FakePlayer:SessionPlayer {
        override val media3:androidx.media3.common.Player?=null
        override val positionMs=0L
        override val durationMs=0L
        override val playing=false
        var preparations=0;var releases=0
        override fun prepare(playback: PreparedPlayback) { preparations++ }
        override fun listen(events: SessionPlayer.Events) {}
        override fun release() { releases++ }
    }
}
