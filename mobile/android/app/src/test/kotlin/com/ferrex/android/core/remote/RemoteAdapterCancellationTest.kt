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

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(manifest=org.robolectric.annotation.Config.NONE,sdk=[28])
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
    private fun host(scope: CoroutineScope,gate: CompletableDeferred<Unit>?=null,native: Boolean=false)=PlaybackSessionHost(
        bind={ route -> BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},preparationSource=PlaybackPreparationSource {
            if(gate!=null) withContext(NonCancellable) { gate.await() }
            ApiResult.Success(PreparedPlayback(route,"https://example.test/synthetic",0,60))
        }) },changes=MutableStateFlow(Unit),makePlayer={FakePlayer(native).also(made::add)},ownerScope=scope,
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
        adapter.command(CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(8u),item))))
        at=4;adapter.sample(null);assertEquals(OwnerRev(8u),adapter.state.session?.owner_rev)
        val prepare=load(session,item,Role.Follower)
        adapter.command(prepare.copy(body=CommandBody.Load((prepare.body as CommandBody.Load).value.copy(owner_rev=OwnerRev(8u)))))
        at=5;adapter.sample(null)
        assertEquals(Role.Leader,adapter.state.session?.role);assertEquals(launch,host.launchId)
    }
    @Test fun unobservedControlAndQueuedTimeCannotBlockReplacementOrRestartBound()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also { it.observe(boot,0,0,0,0) }; var at=0L; var playing=true
        val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},
            DeviceState("fixture",true,false,1_000_000u,null),sampleFacts=facts@{
                val active=host.activeRoute ?: return@facts null
                OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,playing,!playing,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.Leader));runCurrent();at=1;adapter.sample(null)
        val control=CommandPayload(id(),null,CommandBody.Control(Control(session,Action.Pause)))
        adapter.command(control) // Setter accepted, but later local Play keeps native observation Playing.
        assertTrue(results.none { it.first.id==control.id })
        assertTrue(host.dispatchControl(PlaybackControl.SetPlaying(true)))
        val next=Item(id(),Kind.Video);val replacement=load(id(),next,Role.Leader)
        at=2;adapter.command(replacement)
        repeat(300) {adapter.command(CommandPayload(id(),null,CommandBody.Discard(Discard(id(),item))))}
        at=4_999_999;adapter.command(control) // duplicate cannot restart first arrival
        at=5_000_002;adapter.sample(null);runCurrent()
        assertTrue(results.any { it.first.id==control.id && it.second is CommandResult.Err })
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
        at=20_000_003;adapter.command(replacement);adapter.sample(null);runCurrent()
        assertNull(host.activeRoute)
    }
    @Test fun adaptivePreparationAndPlayingCorrectionCompleteWithChangingNativeDelays()=runTest(dispatcher) {
        for(delays in listOf(listOf(200_000L,80_000L,300_000L),listOf(40_000L,350_000L,90_000L))) {
            val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
            val clock=RemoteClock().also {it.observe(boot,0,0,0,0)}
            var at=0L;var requested=0L;var position=0L;var playing=false;var buffering=false
            val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
            val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},DeviceState("fixture",true,false,1_000_000u,null),
                sampleFacts={OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id.value,sampledUs=at,requestedUs=requested,uncertaintyUs=0,positionUs=position.takeUnless {buffering},playing=playing && !buffering,paused=!playing && !buffering,loading=false,rendered=true,rate=made.last().speed,volume=1f,failure=null)})
            adapter.command(load(session,item,Role.Follower));runCurrent();at=1;requested=1;adapter.sample(null)
            val player=made.last();player.nativeCalls.clear();player.seekPositions.clear()
            var calls=0;var seeks=0;var seekAt:Long?=null;var seekTarget=0L;var startAt:Long?=null
            var leader=Timeline(boot,0u,1_000_000u,1_000_000)
            fun follow()=CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,leader)))
            var current=follow();adapter.command(current)
            var firstCompleted=false;var refreshed=false;var lateQuery=false
            for(step in 0 until 1_500) {
                at+=10_000;requested=at
                if(seekAt?.let {at>=it}==true) {position=seekTarget;buffering=false;seekAt=null}
                else if(playing && !buffering) position+=(10_000*player.speed).toLong()
                if(startAt?.let {at>=it}==true) {playing=true;startAt=null}
                if(!refreshed && buffering) {current=follow();adapter.command(current);refreshed=true}
                if(!lateQuery && startAt!=null) {requested=1;lateQuery=true}
                adapter.sample(null)
                while(calls<player.nativeCalls.size) {
                    when(player.nativeCalls[calls++]) {
                        "playing:false" -> {playing=false;startAt=null}
                        "playing:true" -> startAt=at+if(firstCompleted) 120_000 else 40_000
                        "seekTo" -> {
                            seekTarget=player.seekPositions[seeks]*1000
                            seekAt=at+delays[seeks.coerceAtMost(delays.lastIndex)];seeks++;buffering=true
                        }
                    }
                }
                if(results.any {it.first==current && it.second==CommandResult.Ok}) {
                    if(!firstCompleted) {
                        assertTrue("initial native preparation and bounded rate response must converge",at<5_000_000)
                        assertTrue("80ms start lag stays in the approved rate band",seeks<=3)
                        firstCompleted=true
                        // Same item/output, changed source position and changed native seek latency.
                        leader=leader.copy(anchor_us=at.toULong(),position_us=(leader.positionAt(at)+600_000).toULong())
                        current=follow();adapter.command(current)
                    } else {
                        assertTrue("playing seek may advance past its static target before the next query",at<15_000_000)
                        assertTrue(lateQuery);assertEquals(Role.Follower,adapter.state.session?.role)
                        adapter.cancelUnpromoted();break
                    }
                }
            }
            assertTrue("both exact Follow commands must complete from fresh native alignment",results.any {it.first==current && it.second==CommandResult.Ok})
            assertTrue(firstCompleted)
        }
    }
    @Test fun delayedNativeStartInsideRateBandDoesNotSeekAgain()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)}
        var at=0L;var position=0L;var playing=false
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{_,_->},
            DeviceState("fixture",true,false,1_000_000u,null),sampleFacts={
                OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id.value,
                    sampledUs=at,requestedUs=at,uncertaintyUs=0,positionUs=position,
                    playing=playing,paused=!playing,loading=false,rendered=true,rate=1f,volume=1f,failure=null)
            })
        adapter.command(load(session,item,Role.Follower));runCurrent();at=1;adapter.sample(null)
        adapter.command(CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,
            Timeline(boot,0u,0u,1_000_000)))))
        at=2;adapter.sample(null);at=3;adapter.sample(null)
        val player=made.last()
        assertTrue("ordinary Play must be applied before the delayed progress report",player.nativeCalls.contains("playing:true"))
        val seeks=player.seekPositions.size
        // The first actual progressing report arrives 40ms later, 20ms behind
        // the leader. This belongs to the approved rate band, not a new seek.
        at=40_000;position=20_000;playing=true;adapter.sample(null)
        assertEquals("20ms actual start lag must use bounded rate correction, not a hard seek",seeks,player.seekPositions.size)
    }
    @Test fun readyPlayingWithoutProgressCannotTriggerAnotherSeek()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)};var at=0L;var playing=false
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts={OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id.value,sampledUs=at,requestedUs=at,uncertaintyUs=0,positionUs=0,playing=playing,paused=!playing,loading=false,rendered=true,rate=1f,volume=1f,failure=null)})
        adapter.command(load(session,item,Role.Follower));runCurrent();at=1;adapter.sample(null)
        adapter.command(CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,Timeline(boot,0u,0u,1_000_000)))))
        at=2;adapter.sample(null);at=3;adapter.sample(null)
        playing=true;val player=made.last();val seeks=player.seekPositions.size
        // READY/PlayWhenReady may precede actual decoder/render progress.
        for(delay in listOf(40_000L,350_000L,900_000L)) {
            at=delay;adapter.sample(null)
            assertEquals("a fresh but stationary READY report cannot prove native start or trigger a drift seek",seeks,player.seekPositions.size)
        }
    }
    @Test fun delayedNativeReadinessReplansFutureStartFromChangingObservedLatency()=runTest(dispatcher) {
        for(delays in listOf(listOf(200_000L,80_000L),listOf(40_000L,350_000L))) {
            val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
            val clock=RemoteClock().also {it.observe(boot,0,0,0,0)}
            var at=0L;var position:Long?=0L
            val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),
                sampleFacts={OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id.value,sampledUs=at,requestedUs=at,uncertaintyUs=0,positionUs=position,playing=false,paused=position!=null,loading=false,rendered=true,rate=1f,volume=1f,failure=null)})
            adapter.command(load(session,item,Role.Follower));runCurrent();at=1;adapter.sample(null)
            val leader=Timeline(boot,0u,1_000_000u,1_000_000)
            adapter.command(CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,leader))))
            at=2;adapter.sample(null)
            val player=made.last()
            for(delay in delays) {
                val target=player.seekPositions.last()*1000
                position=null;at+=delay/2;adapter.sample(null)
                val seeks=player.seekPositions.size
                // Source refresh while the same ordinary seek is buffering.
                adapter.command(CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,leader.copy(anchor_us=at.toULong(),position_us=leader.positionAt(at).toULong())))))
                at+=delay-delay/2;position=target;adapter.sample(null)
                assertFalse("native readiness after a missed anchor must not start playback against the past",player.nativeCalls.contains("playing:true"))
                if(target<leader.positionAt(at)-15_000) {
                    assertEquals("one completed late seek produces one adaptive future preparation",seeks+1,player.seekPositions.size)
                    assertTrue("future target adapts to this observed seek delay",player.seekPositions.last()*1000>=leader.positionAt(at+delay)-1000)
                } else assertEquals("ready before the future anchor must wait without another seek",seeks,player.seekPositions.size)
            }
            adapter.cancelUnpromoted()
        }
    }
    @Test fun bufferingFollowRefreshWaitsForNativeSeekAndPostPlaySamples()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)};var at=0L;var requested=0L
        var position:Long?=0L;var playing=false;var paused=true
        val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts={OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id.value,sampledUs=at,requestedUs=requested,uncertaintyUs=0,positionUs=position,playing=playing,paused=paused,loading=false,rendered=true,rate=1f,volume=1f,failure=null)})
        adapter.command(load(session,item,Role.Follower));runCurrent();at=1;requested=1;adapter.sample(null)
        val first=CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,Timeline(boot,0u,1_000_000u,1_000_000))))
        adapter.command(first);made.single().nativeCalls.clear();at=2;requested=2;adapter.sample(null)
        assertEquals(1,made.single().nativeCalls.count {it=="seekTo"})
        // An actual query during the ordinary seek has no steady native position.
        position=null;paused=false
        at=3;requested=3;adapter.sample(null)
        val refresh=CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,Timeline(boot,4u,1_000_004u,1_000_000))))
        at=4;adapter.command(refresh);at=5;requested=5;adapter.sample(null);at=6;requested=6;adapter.sample(null)
        assertEquals("buffering and refreshed source facts must not restart the in-flight ordinary seek",1,made.single().nativeCalls.count {it=="seekTo"})
        assertTrue(results.none {it.first==refresh})
        // Seek finishes; Play is now issued from factual Ready/Paused output.
        at=7;requested=7;position=1_000_007;paused=true;adapter.sample(null)
        assertTrue(made.single().nativeCalls.contains("playing:true"))
        playing=true;paused=false
        at=8;requested=6;position=1_000_008;adapter.sample(null) // in-flight before last Play
        at=9;requested=9;position=1_000_009;adapter.sample(null)
        assertTrue("both alignment samples must follow the latest ordinary mutation",results.none {it.first==refresh})
        at=10;requested=10;position=1_000_010;adapter.sample(null)
        assertTrue(results.any {it.first==refresh && it.second==CommandResult.Ok})
    }
    @Test fun refreshedPlayingFollowTracksWithoutRepeatingPauseAndSeek()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)};var at=0L;var playing=false
        val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts={OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id.value,sampledUs=at,requestedUs=at,uncertaintyUs=0,positionUs=if(playing) at else 0,playing=playing,paused=!playing,loading=false,rendered=true,rate=1f,volume=1f,failure=null)})
        adapter.command(load(session,item,Role.Follower));runCurrent();at=1;adapter.sample(null)
        val first=CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,Timeline(boot,0u,0u,1_000_000))))
        adapter.command(first);at=2;adapter.sample(null);playing=true
        at=3;adapter.sample(null);at=4;adapter.sample(null)
        assertTrue(results.any {it.first==first && it.second==CommandResult.Ok})
        made.single().nativeCalls.clear()
        val refresh=CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,Timeline(boot,4u,4u,1_000_000))))
        adapter.command(refresh);at=5;adapter.sample(null);at=6;adapter.sample(null)
        assertTrue("refreshed live timeline must not restart ordinary pause/seek",made.single().nativeCalls.none {it=="playing:false" || it=="seekTo"})
        assertTrue(results.any {it.first==refresh && it.second==CommandResult.Ok})
    }
    @Test fun currentFollowNeedsFreshNativeFactsAndPublishesStateBeforeItsResult()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also { it.observe(boot,0,0,0,0) };var at=0L;var requested=0L
        val events=mutableListOf<Pair<String,Any>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},
            {events+="State" to it},{c,r->events+="Result" to (c to r)},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts={OrdinaryPlaybackFacts(host.launchId,item.id.value,at,requested,0,0,false,true,false,true,1f,1f,null)})
        adapter.command(load(session,item,Role.Follower));runCurrent();at=1;requested=1;adapter.sample(null)
        assertEquals(session,adapter.state.session?.id) // Host launchId did not remint the remote session.
        val follow=CommandPayload(id(),null,CommandBody.Follow(Follow(session,item,Timeline(boot,0u,0u,0))))
        adapter.command(follow);events.clear()
        at=2;requested=2;adapter.sample(null) // schedules ordinary pause/seek
        at=3;requested=0;adapter.sample(null) // a late old native query cannot acknowledge Follow
        assertTrue(events.none { it.first=="Result" })
        at=4;requested=4;adapter.sample(null)
        assertTrue(events.none { it.first=="Result" })
        at=5;requested=5;adapter.sample(null)
        assertEquals(listOf("State","Result"),events.takeLast(2).map {it.first})
        assertEquals(adapter.state,events[events.lastIndex-1].second)
        assertEquals(follow to CommandResult.Ok,events.last().second)
    }
    @Test fun nextKeepsFiveSecondControlBoundWhileOrdinaryReplacementMetadataIsPending()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val old=Item(id(),Kind.Video);val next=Item(id(),Kind.Video);val replacement=Item(id(),Kind.Video)
        val clock=RemoteClock().also { it.observe(boot,0,0,0,0) };var at=0L;val gate=CompletableDeferred<Unit>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{item -> if(item==next) withContext(NonCancellable) {gate.await()};route(item)}, {},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{ val active=host.activeRoute ?: return@facts null;OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,true,false,false,true,1f,1f,null) })
        val initial=load(session,old,Role.Leader)
        adapter.command(initial.copy(body=CommandBody.Load((initial.body as CommandBody.Load).value.copy(queue=listOf(next)))))
        runCurrent();at=1;adapter.sample(null)
        adapter.command(CommandPayload(id(),null,CommandBody.Control(Control(session,Action.Next(Next(old.id))))));runCurrent()
        at=6_000_001;adapter.sample(null)
        adapter.command(load(id(),replacement,Role.Leader));runCurrent()
        assertEquals(replacement.id.value,host.activeRoute?.logicalMediaId)
        gate.complete(Unit);runCurrent()
        assertEquals(replacement.id.value,host.activeRoute?.logicalMediaId)
    }
    @Test fun prematureAdoptDoesNotCancelOrdinaryLoadAndLateRepeatCorrectsTheRenderedOwner()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.Video);val gate=CompletableDeferred<Unit>()
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)};var at=0L
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{gate.await();route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{if(host.activeRoute==null)return@facts null;OrdinaryPlaybackFacts(host.launchId,item.id.value,at,at,0,0,false,true,false,true,1f,1f,null)})
        val adopt=CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(2u),item)))
        adapter.command(load(session,item,Role.Follower));runCurrent()
        adapter.command(adopt)
        gate.complete(Unit);runCurrent();assertNotNull(host.activeRoute)
        at=1;adapter.sample(null)
        assertEquals(Role.Follower,adapter.state.session?.role)
        at=60_000_000;adapter.command(adopt);adapter.sample(null)
        assertEquals(Role.Leader,adapter.state.session?.role);assertEquals(OwnerRev(2u),adapter.state.session?.owner_rev)
        assertNotNull(host.activeRoute)
    }
    @Test fun approvedTieAdoptRaisesExistingLeaderWithoutReload()=runTest(dispatcher) {
        val host=host(backgroundScope)
        val session=id(); val item=Item(id(),Kind.Video)
        val clock=RemoteClock().also { it.observe(boot,0,0,0,0) }
        var at=0L
        val results=mutableListOf<Pair<CommandPayload,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{c,r->results+=c to r},
            DeviceState("fixture",true,false,1_000_000u,null), sampleFacts={
                OrdinaryPlaybackFacts(host.launchId,item.id.value,at,at,0,0,true,false,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.Leader))
        runCurrent(); at=1; adapter.sample(null)
        assertEquals(Rendering.Playing,adapter.state.session?.rendering)
        assertEquals(Role.Leader,adapter.state.session?.role)
        val launch=host.launchId
        val adopt=CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(2u),item)))
        // The hub chose this already-rendering leader to resolve equal-revision ownership.
        adapter.command(adopt)
        at=2; adapter.sample(null)
        assertEquals("approved tie recovery must raise the current leader",OwnerRev(2u),adapter.state.session?.owner_rev)
        assertEquals(Role.Leader,adapter.state.session?.role)
        assertEquals(launch,host.launchId)
        assertEquals(1,made.single().preparations)
        assertTrue(results.any { it.first==adopt && it.second==CommandResult.Ok })
    }
    @Test fun bufferingAdoptObservationExpiresWithoutBlockingReplacementLoad()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.Video);val next=Item(id(),Kind.Video)
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)};var at=0L;var playing=true
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{val active=host.activeRoute ?: return@facts null;OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,playing,false,false,true,1f,1f,null)})
        adapter.command(load(session,item,Role.Leader));runCurrent();at=1;adapter.sample(null)
        adapter.command(CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(2u),item))))
        playing=false;at=2;adapter.sample(null);assertEquals(Rendering.Buffering,adapter.state.session?.rendering)
        at=19_000_000;adapter.command(load(id(),next,Role.Leader));runCurrent();assertEquals(item.id.value,host.activeRoute?.logicalMediaId)
        at=21_000_000;adapter.sample(null);runCurrent()
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
    }
    @Test fun fullAdapterQueueRetiresOnlyItsLinkInsteadOfDroppingTheCommand()=runTest(dispatcher) {
        val host=host(backgroundScope);val gate=CompletableDeferred<Unit>();var overflows=0
        val adapter=RemoteAdapter(host,backgroundScope,RemoteClock(),{boot},{0L},{gate.await();route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),overflow={overflows++})
        adapter.command(load(id(),Item(id(),Kind.Video),Role.Follower));runCurrent()
        repeat(65) {adapter.command(load(id(),Item(id(),Kind.Video),Role.Leader))}
        assertEquals(1,overflows);assertNull(host.activeRoute)
        gate.complete(Unit);runCurrent();assertNull(host.activeRoute)
    }
    @Test fun mainLoopDeadlineStillRunsWhileNativeObservationIsSuspended()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.Video);val next=Item(id(),Kind.Video)
        val clock=RemoteClock().also {it.observe(boot,0,0,0,0)};var at=0L;var blocked=false;val gate=CompletableDeferred<Unit>()
        val adapter=RemoteAdapter(host,backgroundScope,clock,{boot},{at},{route(it)},{},{_,_->},DeviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{if(blocked) {gate.await();return@facts null};OrdinaryPlaybackFacts(host.launchId,item.id.value,at,at,0,0,true,false,false,true,1f,1f,null)})
        adapter.command(load(session,item,Role.Leader));runCurrent();at=1;adapter.sample(null)
        adapter.command(CommandPayload(id(),null,CommandBody.Adopt(Adopt(session,OwnerRev(2u),item))))
        blocked=true;val sampling=backgroundScope.launch {adapter.sample(null)};runCurrent()
        at=19_000_000;adapter.command(load(id(),next,Role.Leader));at=21_000_000;adapter.tick();runCurrent()
        assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
        gate.complete(Unit);sampling.join();assertEquals(next.id.value,host.activeRoute?.logicalMediaId)
    }
    private class FakePlayer(native: Boolean=false):SessionPlayer {
        val nativeCalls=mutableListOf<String>()
        val seekPositions=mutableListOf<Long>()
        var speed=1f
        override val media3:androidx.media3.common.Player?=if(!native) null else java.lang.reflect.Proxy.newProxyInstance(
            androidx.media3.common.Player::class.java.classLoader,arrayOf(androidx.media3.common.Player::class.java)) { self,method,args ->
            when(method.name) {
                "setPlaybackParameters" -> {speed=(args?.get(0) as androidx.media3.common.PlaybackParameters).speed;null}
                "setPlayWhenReady" -> {nativeCalls+="playing:${args?.get(0)}";null}
                "seekTo" -> {nativeCalls+="seekTo";seekPositions+=(args?.last() as Number).toLong();null}
                "isCommandAvailable" -> true
                "getVolume" -> 1f
                "getDuration","getCurrentPosition" -> 0L
                "getPlaybackState" -> androidx.media3.common.Player.STATE_READY
                "getPlayWhenReady","isPlaying" -> true
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self===args?.get(0)
                else -> null
            }
        } as androidx.media3.common.Player
        override val positionMs=0L
        override val durationMs=0L
        override val playing=false
        var preparations=0;var releases=0
        override fun prepare(playback: PreparedPlayback) { preparations++ }
        override fun listen(events: SessionPlayer.Events) {}
        override fun release() { releases++ }
    }
}
