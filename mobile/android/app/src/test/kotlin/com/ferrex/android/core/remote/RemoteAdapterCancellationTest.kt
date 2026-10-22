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
