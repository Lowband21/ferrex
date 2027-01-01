package com.ferrex.android.core.remote

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.playback.*
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmScreen
import com.ferrex.remote.core.*
import com.ferrex.remote.core.Command
import com.ferrex.remote.core.Item
import com.ferrex.remote.core.Start
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import java.util.UUID

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(manifest = org.robolectric.annotation.Config.NONE, sdk = [28], application = android.app.Application::class)
@OptIn(ExperimentalCoroutinesApi::class)
class RemoteAdapterCancellationTest {
    private val dispatcher=StandardTestDispatcher()
    private fun id()=UUID.randomUUID().toString()
    private val boot=id()
    private val connection=RemoteContext("fixture",id(),1u,1u)
    /** Serde's Load defaults; the generated variant has none. */
    private fun loadBody(session: SessionId,ownerRev: OwnerRev,item: Item,from: From,start: Start,queue: List<Item>,role: Role=Role.LEADER,
        leader: DeviceKey?=null,timeline: PlaybackTimeline?=null,trackIntent: TrackIntent?=null)=
        CommandBody.Load(trackIntent,session,ownerRev,item,from,start,queue,role,leader,timeline)
    private fun route(item: Item)=PlaybackRouteContract(item.id,item.id,BrowseMediaType.Movie,0.0,false,"synthetic")
    private val made=mutableListOf<FakePlayer>()
    private val hosts=mutableListOf<PlaybackSessionHost>()
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun close() { hosts.forEach { it.close() }; Dispatchers.resetMain() }
    private val binders=mutableMapOf<PlaybackSessionHost,(PlaybackRouteContract)->BoundPlaybackSession>()
    private fun host(scope: CoroutineScope,gate: CompletableDeferred<Unit>?=null,native: Boolean=false,
        /** What the server is asked about each film, which never answers. */
        asked: MutableList<String>?=null): PlaybackSessionHost {
        val bind: (PlaybackRouteContract)->BoundPlaybackSession = { route ->
            BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},preparationSource=PlaybackPreparationSource {
                if(gate!=null) withContext(NonCancellable) { gate.await() }
                val prepared=ApiResult.Success(PreparedPlayback(route,"https://example.test/synthetic",0,60))
                currentCoroutineContext()[FilmOpening]?.open(0) { prepared } ?: prepared
            },filmCalls={ request -> request.body?.let { asked?.add(it.decodeToString()) };null })
        }
        return PlaybackSessionHost(bind=bind,changes=MutableStateFlow(Unit),makePlayer={FakePlayer(native).also(made::add)},ownerScope=scope,
            openFilm={ route,before -> if(asked==null) null else before?.next(route.targetMediaId)
                ?: FilmOpening(FilmPlaybackHandle(route.targetMediaId)) { FilmDevice(emptyList(),FilmScreen(1920u,1080u),2u) } })
            .also { hosts+=it;binders[it]=bind }
    }
    private fun admitted(host: PlaybackSessionHost,route: PlaybackRouteContract)=
        PlaybackAdmission.Ready(BoundPlaybackTarget(route,binders.getValue(host)(route)))
    private fun adapter(host: PlaybackSessionHost,scope: CoroutineScope,resolve: suspend (Item)->PlaybackRouteContract?)=
        RemoteAdapter(host,scope,{null},{connection},{boot},{1L},{ item ->
            resolve(item)?.let { admitted(host,it) } ?: PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable)
        },{}, {_,_->},deviceState("fixture",true,false,1_000_000u,null))
    private fun load(session: SessionId,item: Item,role: Role)=Command(id(),null,
        loadBody(session,1u,item,From.Start,if(role==Role.FOLLOWER) Start.PREPARE else Start.PLAYING,emptyList(),role))
    @Test fun privateTransportReportsOnlyRenderedControlsAndRejectsAStaleSession() = runTest(dispatcher) {
        val host = host(backgroundScope)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        var at = 0L
        var revoked = false
        var allowed = true
        var playing = true
        var requested = true
        var position = 900L
        var seeked = -1L
        val results = mutableListOf<Pair<Command, CommandResult>>()
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { at },
            { error("a catalog stream must never enter ordinary admission") }, {}, { c, r -> results += c to r },
            deviceState("fixture", true, false, 1_000_000u, null))
        val privateOutput = CatalogOutput(false, {
            if (allowed) CatalogOutput.Facts(if (playing) Rendering.PLAYING else Rendering.PAUSED,
                position, 32_000, 0.5f) else null
        }, { requested = it; true }, { seeked = it; true }, {}, { revoked = true })
        assertTrue(adapter.attachCatalog(privateOutput))
        assertFalse(adapter.attachCatalog(privateOutput))
        adapter.availability(true, false)
        assertFalse(adapter.state.acceptsRemoteStart)
        at = 50
        adapter.sample(null)
        val active = requireNotNull(adapter.state.session)
        assertTrue(active.controlOnly)
        assertEquals(Kind.AUDIO, active.item.kind)
        assertTrue(active.queue.isEmpty())
        assertNull(active.channel)

        val pause = Command(id(), null, CommandBody.Control(active.id, Action.Pause))
        adapter.command(pause)
        assertFalse(requested)
        at += 10_000
        adapter.sample(null)
        assertTrue(results.isEmpty())
        playing = false
        at += 10_000
        adapter.sample(null)
        assertEquals(pause to CommandResult.Ok, results.single())
        val seek = Command(id(), null, CommandBody.Control(active.id, Action.Seek(active.item.id, 4_000_000u)))
        adapter.command(seek)
        assertEquals(4000L, seeked)
        at += 10_000
        adapter.sample(null)
        assertEquals(1, results.size)
        position = seeked
        at += 10_000
        adapter.sample(null)
        assertEquals(seek to CommandResult.Ok, results.last())

        for (refused in listOf(
            Command(id(), null, CommandBody.Control(id(), Action.Play)),
            Command(id(), null, CommandBody.Control(active.id, Action.Seek(id(), 33_000u))),
            Command(id(), null, CommandBody.Control(active.id, Action.Next(active.item.id))),
            load(id(), active.item, Role.LEADER),
        )) {
            adapter.command(refused)
            assertTrue(results.last().first == refused && results.last().second is CommandResult.Err)
        }
        val play = Command(id(), null, CommandBody.Control(active.id, Action.Play))
        adapter.command(play)
        allowed = false
        at += 10_000
        adapter.sample(null)
        assertTrue(revoked)
        assertTrue(results.last().first == play && results.last().second is CommandResult.Err)
        assertNull(adapter.state.session)
        assertTrue(made.isEmpty())
    }
    @Test fun receivedTrackIntentReachesPreparationAndNewPlayDoesNotInheritIt() = runTest(dispatcher) {
        val host = host(backgroundScope)
        val adapter = adapter(host, backgroundScope) { route(it) }
        val intent = TrackIntent(SubtitleMode.OFF, "ja", null)
        val incoming = load(id(), Item(id(), Kind.VIDEO), Role.LEADER)
        adapter.command(incoming.copy(body = (incoming.body as CommandBody.Load).copy(trackIntent = intent)))
        runCurrent()
        assertEquals(PlaybackTrackPreferences("ja", null, true, "off"), made.last().lastPrepared?.trackPreferences)
        // This fixture never reports rendered output, so the first Load remains pending.
        // Close it before issuing an independent Play; pending loads correctly queue replacements.
        adapter.command(Command(id(), null, CommandBody.Release((incoming.body as CommandBody.Load).session, 2u)))
        runCurrent()
        adapter.command(load(id(), Item(id(), Kind.VIDEO), Role.LEADER)); runCurrent()
        assertEquals(PlaybackTrackPreferences(), made.last().lastPrepared?.trackPreferences)
    }
    @Test fun backAndLocalSelectionCacheClosedPrepareBeforeAnyResend()=runTest(dispatcher) {
        for(kind in listOf("back","local","lost","identity")) {
            val host=host(backgroundScope);val results=mutableListOf<CommandResult>()
            val adapter=RemoteAdapter(host,backgroundScope,{null},{connection},{boot},{1L},{admitted(host,route(it))},{},{_,r->results+=r},deviceState("fixture",true,false,1_000_000u,null))
            host.onOrdinarySourceSelection=adapter::localSelection
            val command=load(id(),Item(id(),Kind.VIDEO),Role.FOLLOWER)
            adapter.command(command);runCurrent();val players=made.size
            when(kind) {"back"->host.finish();"local"->adapter.localSelection();"lost"->adapter.cancelUnpromoted();else->adapter.identityChanged()}
            assertTrue(results.single() is CommandResult.Err)
            assertEquals("Playback was closed on this device.",(results.single() as CommandResult.Err).detail)
            adapter.reset();adapter.command(command);runCurrent()
            assertEquals("resend cannot reopen after $kind",players,made.size);assertNull(host.activeRoute)
            assertEquals(results.first(),results.last())
        }
    }

    @Test fun fifoDiscardThenReplacementRejectsOldUncancellableMetadataCompletion()=runTest(dispatcher) {
        val old=Item(id(),Kind.VIDEO);val next=Item(id(),Kind.VIDEO);val session=id()
        val gate=CompletableDeferred<Unit>();val host=host(backgroundScope)
        val adapter=adapter(host,backgroundScope) { item -> if(item==old) withContext(NonCancellable) { gate.await() }; route(item) }
        adapter.command(load(session,old,Role.FOLLOWER));runCurrent()
        adapter.command(Command(id(),null,CommandBody.Discard(session,old)))
        adapter.command(load(session,next,Role.FOLLOWER));runCurrent()
        assertEquals(next.id,host.activeRoute?.logicalMediaId)
        val launch=host.launchId
        gate.complete(Unit);runCurrent()
        assertEquals(launch,host.launchId)
        assertEquals(next.id,host.activeRoute?.logicalMediaId)
        assertEquals(1,made.size)
    }
    @Test fun linkLossCancelsOrdinaryPreparationAfterLaunchJobAlreadyReturned()=runTest(dispatcher) {
        val gate=CompletableDeferred<Unit>();val host=host(backgroundScope,gate)
        val adapter=adapter(host,backgroundScope) { route(it) }
        adapter.command(load(id(),Item(id(),Kind.VIDEO),Role.LEADER));runCurrent()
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
        val old=Item(id(),Kind.VIDEO)
        val next=Item(id(),Kind.VIDEO)
        val adapter=RemoteAdapter(host,backgroundScope,{null},{connection},{boot},
            { testScheduler.currentTime * 1000 },{ admitted(host,route(it)) },{}, {_,_->},
            deviceState("fixture",true,false,1_000_000u,null))
        try {
            adapter.command(load(id(),old,Role.LEADER))
            runCurrent()
            assertEquals(old.id,host.activeRoute?.logicalMediaId)
            advanceTimeBy(46_000)
            adapter.sample(null)
            adapter.command(load(id(),next,Role.LEADER))
            runCurrent()
            assertEquals("expired native work cannot retain the receiver",next.id,host.activeRoute?.logicalMediaId)
        } finally {
            gate.complete(Unit)
            runCurrent()
        }
        assertEquals(next.id,host.activeRoute?.logicalMediaId)
    }
    @Test fun releasePreviouslyWithoutRendererAppliesAfterLateLoad()=runTest(dispatcher) {
        val host=host(backgroundScope)
        val adapter=RemoteAdapter(host,backgroundScope,{null},{connection},{boot},{testScheduler.currentTime*1000},{admitted(host,route(it))},{},{_,_->},deviceState("fixture",true,false,1_000_000u,null))
        val session=id()
        val release=Command(id(),null,CommandBody.Release(session,2u))
        adapter.command(release)
        assertNull(host.activeRoute)
        adapter.command(load(session,Item(id(),Kind.VIDEO),Role.LEADER))
        runCurrent()
        assertNotNull(host.activeRoute)
        advanceTimeBy(60_000)
        adapter.command(release)
        assertNull("an absolute Release must apply to a later matching renderer",host.activeRoute)
    }
    @Test fun staleAdoptCannotDemoteAndNoopReleaseCannotReleaseNewerLeader()=runTest(dispatcher) {
        val host=host(backgroundScope); val session=id(); val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) }
        var at=0L
        val results=mutableListOf<Pair<Command,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},
            deviceState("fixture",true,false,1_000_000u,null), sampleFacts={
                OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,false,true,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.FOLLOWER)); runCurrent(); at=1; adapter.sample(null)
        val adopt=Command(id(),null,CommandBody.Adopt(session,5u,item))
        adapter.command(adopt); at=2; adapter.sample(null)
        assertEquals(5uL,adapter.state.session?.ownerRev)
        adapter.command(Command(id(),null,CommandBody.Adopt(session,2u,item)))
        at=3; adapter.sample(null)
        assertEquals(5uL,adapter.state.session?.ownerRev)
        assertTrue(results.last().second is CommandResult.Err)
        adapter.command(Command(id(),null,CommandBody.Release(session,3u)))
        assertNotNull(host.activeRoute)
        val launch=host.launchId
        adapter.command(Command(id(),null,CommandBody.Discard(session,item)))
        adapter.cancelUnpromoted() // Failed/lost shared handoff cannot stop a source Leader.
        assertEquals(launch,host.launchId);assertNotNull(host.activeRoute)
        adapter.command(Command(id(),null,CommandBody.Adopt(session,8u,item)))
        at=4;adapter.sample(null);assertEquals(8uL,adapter.state.session?.ownerRev)
        val prepare=load(session,item,Role.FOLLOWER)
        adapter.command(prepare.copy(body=(prepare.body as CommandBody.Load).copy(ownerRev=8u)))
        at=5;adapter.sample(null)
        assertEquals(Role.LEADER,adapter.state.session?.role);assertEquals(launch,host.launchId)
    }
    @Test fun unobservedControlAndQueuedTimeCannotBlockReplacementOrRestartBound()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) }; var at=0L; var playing=true
        val results=mutableListOf<Pair<Command,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},
            deviceState("fixture",true,false,1_000_000u,null),sampleFacts=facts@{
                val active=host.activeRoute ?: return@facts null
                OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,playing,!playing,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.LEADER));runCurrent();at=1;adapter.sample(null)
        val control=Command(id(),null,CommandBody.Control(session,Action.Pause))
        adapter.command(control) // Setter accepted, but later local Play keeps native observation Playing.
        assertTrue(results.none { it.first.id==control.id })
        assertTrue(host.dispatchControl(PlaybackControl.SetPlaying(true)))
        val next=Item(id(),Kind.VIDEO);val replacement=load(id(),next,Role.LEADER)
        at=2;adapter.command(replacement)
        repeat(300) {adapter.command(Command(id(),null,CommandBody.Discard(id(),item)))}
        at=4_999_999;adapter.command(control) // duplicate cannot restart first arrival
        at=5_000_002;adapter.sample(null);runCurrent()
        assertTrue(results.any { it.first.id==control.id && it.second is CommandResult.Err })
        assertEquals(next.id,host.activeRoute?.logicalMediaId)
        at=20_000_003;adapter.command(replacement);adapter.sample(null);runCurrent()
        assertNull(host.activeRoute)
    }
    @Test fun playingFollowAcquiresMutedFadesInAndKeepsOrRestartsOnRefresh()=runTest(dispatcher) {
        // remap: a better Pong maps server time 5 ms back just before the discontinuous refresh.
        for(remap in listOf(false,true)) for(delays in listOf(listOf(200_000L,80_000L,300_000L),listOf(40_000L,350_000L,90_000L))) {
            val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO)
            val clock=RemoteClock(connection,boot).also { if(remap) it.observe(0u,5_010u,5_010u,20) else it.observe(0u,0u,0u,0) }
            var at=0L;var position=0L;var playing=false;var buffering=false;var playWhenReady=false
            val results=mutableListOf<Pair<Command,CommandResult>>()
            // Like Media3: after Play, a starting output reports playWhenReady (not paused) before it advances.
            val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},deviceState("fixture",true,false,1_000_000u,null),
                sampleFacts={OrdinaryPlaybackFacts(launch=host.launchId,logicalId=item.id,sampledUs=at,requestedUs=at,uncertaintyUs=0,positionUs=position.takeUnless {buffering},playing=playing && !buffering,paused=!playWhenReady && !buffering,loading=false,rendered=true,rate=made.last().speed,volume=1f,failure=null)})
            adapter.command(load(session,item,Role.FOLLOWER));runCurrent();at=1;adapter.sample(null)
            val player=made.last();player.nativeCalls.clear();player.seekPositions.clear()
            var calls=0;var seeks=0;var seekAt:Long?=null;var seekTarget=0L;var startAt:Long?=null
            var leader=PlaybackTimeline(boot,0u,1_000_000u,1_000_000)
            fun follow()=Command(id(),null,CommandBody.Follow(session,item,leader))
            var current=follow();adapter.command(current)
            var completions=0
            for(step in 0 until 2_000) {
                at+=10_000
                if(seekAt?.let {at>=it}==true) {position=seekTarget;buffering=false;seekAt=null}
                else if(playing && !buffering) position+=(10_000*player.speed).toLong()
                if(startAt?.let {at>=it}==true) {playing=true;startAt=null}
                adapter.sample(null)
                while(calls<player.nativeCalls.size) {
                    when(player.nativeCalls[calls++]) {
                        "playing:false" -> {playing=false;playWhenReady=false;startAt=null}
                        "playing:true" -> {
                            assertEquals("the joining output is muted before it plays",0f,player.volume)
                            if(!playWhenReady) startAt=at+60_000
                            playWhenReady=true
                        }
                        "seekTo" -> {
                            seekTarget=player.seekPositions[seeks]*1000
                            seekAt=at+delays[seeks.coerceAtMost(delays.lastIndex)];seeks++;buffering=true
                        }
                    }
                }
                if(results.any {it.first==current && it.second==CommandResult.Ok}) {
                    completions++
                    assertEquals("audio is fully restored before the handoff completes",1f,player.volume)
                    if(completions==1) {
                        assertTrue("acquisition completes within the move budget",at<6_000_000)
                        // An equivalent refresh keeps the finished acquisition: Ok, no seek.
                        val seeksBefore=player.seekPositions.size
                        leader=leader.copy(anchorUs=at.toULong(),positionUs=remoteTimelinePosition(leader,at.toULong()))
                        current=follow();adapter.command(current)
                        assertTrue(results.any {it.first==current && it.second==CommandResult.Ok})
                        assertEquals(seeksBefore,player.seekPositions.size)
                        // A source discontinuity re-acquires, muted again, even when the clock
                        // mapping has just stepped behind the follower's last step.
                        if(remap) clock.observe(at.toULong(),at.toULong(),at.toULong(),at)
                        leader=leader.copy(anchorUs=at.toULong(),positionUs=remoteTimelinePosition(leader,at.toULong())+600_000u)
                        current=follow();adapter.command(current)
                        assertTrue("the moved leader is acquired, not kept as finished",results.none {it.first==current})
                    } else {
                        adapter.cancelUnpromoted()
                        assertEquals("a cancelled follower is never left muted",1f,player.volume)
                        break
                    }
                }
            }
            assertEquals("the initial and the discontinuous Follow both complete",2,completions)
        }
    }
    @Test fun fallbackRestoresMutedAcquisitionBeforePromotionAndRejectsUnrelatedControls()=runTest(dispatcher) {
        for(mode in listOf("fallback","callback","timeout")) {
            val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO)
            val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) }
            var at=0L;var playing=false;var position=0L
            val results=mutableListOf<Pair<Command,CommandResult>>()
            val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},deviceState("fixture",true,false,1_000_000u,null),
                sampleFacts={OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,position,playing,!playing,false,true,made.last().speed,1f,null)})
            adapter.command(load(session,item,Role.FOLLOWER));runCurrent();at=1;adapter.sample(null)
            val follow=Command(id(),null,CommandBody.Follow(session,item,PlaybackTimeline(boot,0u,1_000_000u,1_250_000)))
            adapter.command(follow);at=10_000;adapter.sample(null)
            val player=made.last()
            assertEquals(0f,player.volume)
            host.setOrdinaryRate(1.4f) // In-flight correction, different from the source's nominal rate.
            adapter.command(Command(id(),null,CommandBody.Control(id(),Action.Pause)))
            adapter.command(Command(id(),null,CommandBody.Control(session,Action.Seek(id(),5_000_000u))))
            assertTrue(adapter.following)
            assertEquals("unrelated controls cannot unmute acquisition",0f,player.volume)
            assertEquals("unrelated controls cannot change its burst",1.4f,player.speed)
            if(mode=="timeout") {
                at=20_000_001;adapter.tick()
                assertFalse(adapter.following)
                assertEquals("a failed Follow cannot strand acquisition gain",1f,player.volume)
                assertEquals("a failed Follow cannot strand its burst rate",1.25f,player.speed)
                assertTrue(results.any {it.first==follow && it.second is CommandResult.Err})
                continue
            }
            if(mode=="callback") host.onLocalMutation={_,_->adapter.cancelUnpromoted()}
            val pause=Command(id(),null,CommandBody.Control(session,Action.Pause))
            adapter.command(pause)
            assertFalse(adapter.following)
            assertEquals("fallback restores gain without waiting for Adopt",1f,player.volume)
            if(mode=="callback") {
                assertNull(host.activeRoute)
                at+=10_000;adapter.sample(null)
                assertTrue("callback cancellation must not be overwritten",results.none {it.first==pause && it.second==CommandResult.Ok})
                continue
            }
            assertEquals("fallback restores the source's nominal rate",1.25f,player.speed)
            assertTrue("setter admission isn't native completion",results.none {it.first==pause})
            at+=10_000;adapter.sample(null)
            assertTrue(results.any {it.first==pause && it.second==CommandResult.Ok})
            val seek=Command(id(),null,CommandBody.Control(session,Action.Seek(item.id,5_000_000u)))
            adapter.command(seek);position=5_000_000;at+=10_000;adapter.sample(null)
            val play=Command(id(),null,CommandBody.Control(session,Action.Play))
            adapter.command(play);playing=true;at+=10_000;adapter.sample(null)
            assertTrue(results.any {it.first==play && it.second==CommandResult.Ok})
            assertEquals(Role.FOLLOWER,adapter.state.session?.role)
            assertEquals("playing fallback is audible before promotion",1f,player.volume)
            assertEquals(1.25f,player.speed)
        }
    }
    @Test fun pausedFollowNeedsFreshNativeFactsAndPublishesStateBeforeItsResult()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L;var requested=0L
        val events=mutableListOf<Pair<String,Any>>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},
            {events+="State" to it},{c,r->events+="Result" to (c to r)},deviceState("fixture",true,false,1_000_000u,null),
            sampleFacts={OrdinaryPlaybackFacts(host.launchId,item.id,at,requested,0,0,false,true,false,true,1f,1f,null)})
        adapter.command(load(session,item,Role.FOLLOWER));runCurrent();at=1;requested=1;adapter.sample(null)
        assertEquals(session,adapter.state.session?.id) // Host launchId did not remint the remote session.
        val follow=Command(id(),null,CommandBody.Follow(session,item,PlaybackTimeline(boot,0u,0u,0)))
        adapter.command(follow);events.clear()
        at=2;requested=2;adapter.sample(null) // pauses and seeks to the exact paused position
        at=200_000;requested=0;adapter.sample(null) // a late old native query cannot acknowledge Follow
        assertTrue(events.none { it.first=="Result" })
        at=400_000;requested=400_000;adapter.sample(null)
        assertTrue("one fresh stationary sample is not yet proof",events.none { it.first=="Result" })
        at=600_000;requested=600_000;adapter.sample(null)
        assertTrue("stationary samples must span two settle windows",events.none { it.first=="Result" })
        at=750_000;requested=750_000;adapter.sample(null)
        assertEquals(listOf("State","Result"),events.takeLast(2).map {it.first})
        assertEquals(adapter.state,events[events.lastIndex-1].second)
        assertEquals(follow to CommandResult.Ok,events.last().second)
    }
    @Test fun nextKeepsFiveSecondControlBoundWhileOrdinaryReplacementMetadataIsPending()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val old=Item(id(),Kind.VIDEO);val next=Item(id(),Kind.VIDEO);val replacement=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L;val gate=CompletableDeferred<Unit>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{item -> if(item==next) withContext(NonCancellable) {gate.await()};admitted(host,route(item))}, {},{_,_->},deviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{ val active=host.activeRoute ?: return@facts null;OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,true,false,false,true,1f,1f,null) })
        val initial=load(session,old,Role.LEADER)
        adapter.command(initial.copy(body=(initial.body as CommandBody.Load).copy(queue=listOf(next))))
        runCurrent();at=1;adapter.sample(null)
        adapter.command(Command(id(),null,CommandBody.Control(session,Action.Next(old.id))));runCurrent()
        at=6_000_001;adapter.sample(null)
        adapter.command(load(id(),replacement,Role.LEADER));runCurrent()
        assertEquals(replacement.id,host.activeRoute?.logicalMediaId)
        gate.complete(Unit);runCurrent()
        assertEquals(replacement.id,host.activeRoute?.logicalMediaId)
    }
    @Test fun prematureAdoptDoesNotCancelOrdinaryLoadAndLateRepeatCorrectsTheRenderedOwner()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.VIDEO);val gate=CompletableDeferred<Unit>()
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{gate.await();admitted(host,route(it))},{},{_,_->},deviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{if(host.activeRoute==null)return@facts null;OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,false,true,false,true,1f,1f,null)})
        val adopt=Command(id(),null,CommandBody.Adopt(session,2u,item))
        adapter.command(load(session,item,Role.FOLLOWER));runCurrent()
        adapter.command(adopt)
        gate.complete(Unit);runCurrent();assertNotNull(host.activeRoute)
        at=1;adapter.sample(null)
        assertEquals(Role.FOLLOWER,adapter.state.session?.role)
        at=60_000_000;adapter.command(adopt);adapter.sample(null)
        assertEquals(Role.LEADER,adapter.state.session?.role);assertEquals(2uL,adapter.state.session?.ownerRev)
        assertNotNull(host.activeRoute)
    }
    @Test fun approvedTieAdoptRaisesExistingLeaderWithoutReload()=runTest(dispatcher) {
        val host=host(backgroundScope)
        val session=id(); val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) }
        var at=0L
        val results=mutableListOf<Pair<Command,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},
            deviceState("fixture",true,false,1_000_000u,null), sampleFacts={
                OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,true,false,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.LEADER))
        runCurrent(); at=1; adapter.sample(null)
        assertEquals(Rendering.PLAYING,adapter.state.session?.rendering)
        assertEquals(Role.LEADER,adapter.state.session?.role)
        val launch=host.launchId
        val adopt=Command(id(),null,CommandBody.Adopt(session,2u,item))
        // The hub chose this already-rendering leader to resolve equal-revision ownership.
        adapter.command(adopt)
        at=2; adapter.sample(null)
        assertEquals("approved tie recovery must raise the current leader",2uL,adapter.state.session?.ownerRev)
        assertEquals(Role.LEADER,adapter.state.session?.role)
        assertEquals(launch,host.launchId)
        assertEquals(1,made.single().preparations)
        assertTrue(results.any { it.first==adopt && it.second==CommandResult.Ok })
    }
    @Test fun bufferingAdoptObservationExpiresWithoutBlockingReplacementLoad()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.VIDEO);val next=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L;var playing=true
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{_,_->},deviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{val active=host.activeRoute ?: return@facts null;OrdinaryPlaybackFacts(host.launchId,active.logicalMediaId,at,at,0,0,playing,false,false,true,1f,1f,null)})
        adapter.command(load(session,item,Role.LEADER));runCurrent();at=1;adapter.sample(null)
        adapter.command(Command(id(),null,CommandBody.Adopt(session,2u,item)))
        playing=false;at=2;adapter.sample(null);assertEquals(Rendering.BUFFERING,adapter.state.session?.rendering)
        at=19_000_000;adapter.command(load(id(),next,Role.LEADER));runCurrent();assertEquals(item.id,host.activeRoute?.logicalMediaId)
        at=21_000_000;adapter.sample(null);runCurrent()
        assertEquals(next.id,host.activeRoute?.logicalMediaId)
    }
    @Test fun fullAdapterQueueRetiresOnlyItsLinkInsteadOfDroppingTheCommand()=runTest(dispatcher) {
        val host=host(backgroundScope);val gate=CompletableDeferred<Unit>();var overflows=0
        val adapter=RemoteAdapter(host,backgroundScope,{null},{connection},{boot},{0L},{gate.await();admitted(host,route(it))},{},{_,_->},deviceState("fixture",true,false,1_000_000u,null),overflow={overflows++})
        adapter.command(load(id(),Item(id(),Kind.VIDEO),Role.FOLLOWER));runCurrent()
        repeat(65) {adapter.command(load(id(),Item(id(),Kind.VIDEO),Role.LEADER))}
        assertEquals(1,overflows);assertNull(host.activeRoute)
        gate.complete(Unit);runCurrent();assertNull(host.activeRoute)
    }
    @Test fun mainLoopDeadlineStillRunsWhileNativeObservationIsSuspended()=runTest(dispatcher) {
        val host=host(backgroundScope);val session=id();val item=Item(id(),Kind.VIDEO);val next=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L;var blocked=false;val gate=CompletableDeferred<Unit>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{_,_->},deviceState("fixture",true,false,1_000_000u,null),
            sampleFacts=facts@{if(blocked) {gate.await();return@facts null};OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,true,false,false,true,1f,1f,null)})
        adapter.command(load(session,item,Role.LEADER));runCurrent();at=1;adapter.sample(null)
        adapter.command(Command(id(),null,CommandBody.Adopt(session,2u,item)))
        blocked=true;val sampling=backgroundScope.launch {adapter.sample(null)};runCurrent()
        at=19_000_000;adapter.command(load(id(),next,Role.LEADER));at=21_000_000;adapter.tick();runCurrent()
        assertEquals(next.id,host.activeRoute?.logicalMediaId)
        gate.complete(Unit);sampling.join();assertEquals(next.id,host.activeRoute?.logicalMediaId)
    }
    @Test fun followerEofIsConsumedOnceOnlyAfterMatchingAdoptionAndLateAdoptCannotReviveIt()=runTest(dispatcher) {
        for (advance in listOf(false,true)) {
            val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO);val next=Item(id(),Kind.VIDEO)
            val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L
            var ends=0;var consumed=false;var continuations=0
            val results=mutableListOf<Pair<Command,CommandResult>>()
            lateinit var adapter: RemoteAdapter
            val binding=BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},
                preparationSource=PlaybackPreparationSource {ApiResult.Success(PreparedPlayback(route(item),"https://example.test/synthetic",0,60))},
                ended={_,_->ends++},resumeEnded={
                    if(consumed || adapter.state.session?.role!=Role.LEADER) false else {
                        consumed=true;continuations++
                        if(advance) host.launchReceived(admitted(host,route(next)).value,0.0,false)
                        else host.finish(priorityStop=true)
                        true
                    }
                })
            adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{PlaybackAdmission.Ready(BoundPlaybackTarget(route(it),binding))},{},{c,r->results+=c to r},
                deviceState("fixture",true,false,1_000_000u,null),sampleFacts={
                    OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,false,true,false,true,1f,1f,null,10_000_000)
                })
            host.onNativePlaybackEnded=adapter::nativePlaybackEnded
            adapter.command(load(session,item,Role.FOLLOWER));runCurrent();at=1;adapter.sample(null)
            val native=made.last();native.position=10_000;native.duration=10_000
            native.events.ended();native.events.ended()
            assertEquals(1,ends);assertEquals(0,continuations)
            assertEquals(item.id,host.activeRoute?.logicalMediaId)
            val adopt=Command(id(),null,CommandBody.Adopt(session,2u,item))
            adapter.command(adopt);runCurrent()
            assertEquals(CommandResult.Ok,results.single {it.first.id==adopt.id}.second)
            assertEquals(1,continuations)
            if(advance) assertEquals(next.id,host.activeRoute?.logicalMediaId) else assertNull(host.activeRoute)
            native.events.ended();adapter.command(adopt);runCurrent()
            assertEquals(1,continuations)
            assertTrue(results.last().second is CommandResult.Err)
        }
    }

    @Test fun quiescedSourceRetainsRealEofUntilMatchingAuthorityReturns()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val item=Item(id(),Kind.VIDEO)
        var ends=0
        val binding=BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},
            preparationSource=PlaybackPreparationSource {ApiResult.Success(PreparedPlayback(route(item),"https://example.test/synthetic",0,60))},
            ended={_,_->ends++})
        val context=object: PlaybackContext { override val kind=PlaybackContextKind.Ordinary }
        assertTrue(host.launchExecution(PlaybackExecution(context,route(item),binding,MutableStateFlow(Unit)),origin=PlaybackInputOrigin.Receiver))
        runCurrent()
        val launch=host.launchId;val generation=host.nativeGeneration
        assertSame(context,host.context)
        assertTrue(host.quiesceForTransfer(launch,context))
        made.last().events.ended();made.last().events.ended()
        assertEquals(0,ends)
        assertNotNull(host.retainedNativeEnd(launch,generation))
        assertFalse(host.resumeRetainedNativeEnd(launch+1,generation))
        assertEquals(0,ends)
        assertTrue(host.resumeRetainedNativeEnd(launch,generation))
        assertEquals(1,ends)
        assertFalse(host.resumeRetainedNativeEnd(launch,generation))
        assertEquals(1,ends)
        host.finish(priorityStop=true)
        assertNull(host.retainedNativeEnd(launch,generation))
    }

    @Test fun retainedIdentifiedEofDoesNotAuthorizeNativeReplayOfTheClosedViewing()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val item=Item(id(),Kind.VIDEO)
        val context=object: PlaybackContext { override val kind=PlaybackContextKind.Ordinary }
        val binding=BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},
            preparationSource=PlaybackPreparationSource {ApiResult.Success(PreparedPlayback(route(item),"https://example.test/synthetic",0,60))},
            ended={_,_->})
        assertTrue(host.launchExecution(PlaybackExecution(context,route(item),binding,MutableStateFlow(Unit)),origin=PlaybackInputOrigin.Receiver))
        runCurrent()
        made.last().duration=10_000;made.last().position=10_000
        made.last().events.ended()
        val input=host.localMutationSequence
        assertFalse(host.dispatchControl(PlaybackControl.Seek(1000)))
        assertEquals(input,host.localMutationSequence)
        assertTrue(made.last().seekPositions.isEmpty())
        assertNotNull(host.retainedNativeEnd(host.launchId,host.nativeGeneration))
    }

    @Test fun rejectedNativeControlDoesNotAdvanceInputFenceOrResurrectCancelledFollow()=runTest(dispatcher) {
        val host=host(backgroundScope,native=false);val session=id();val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L
        val results=mutableListOf<CommandResult>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{_,r->results+=r},
            deviceState("fixture",true,false,1_000_000u,null),sampleFacts={
                OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,false,true,false,true,1f,1f,null)
            })
        adapter.command(load(session,item,Role.FOLLOWER));runCurrent();at=1;adapter.sample(null)
        val input=host.localMutationSequence
        adapter.command(Command(id(),null,CommandBody.Control(session,Action.Seek(item.id,100u))))
        assertEquals(input,host.localMutationSequence)
        assertTrue(results.last() is CommandResult.Err)
    }

    @Test fun seekOvershootInlineEofAcknowledgesExactCommandBeforeOwnerExits()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L
        val results=mutableListOf<Pair<Command,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},
            deviceState("fixture",true,false,1_000_000u,null),sampleFacts={
                OrdinaryPlaybackFacts(host.launchId,item.id,at,at,0,0,true,false,false,true,1f,1f,null,10_000_000)
            })
        host.onNativePlaybackEnded=adapter::nativePlaybackEnded
        adapter.command(load(session,item,Role.LEADER));runCurrent();at=1;adapter.sample(null)
        val seek=Command(id(),null,CommandBody.Control(session,Action.Seek(item.id,30_000_000u)))
        val native=made.single();native.duration=10_000;native.position=10_000
        native.onSeek={
            // A late event from an older launch cannot resolve this new seek.
            adapter.nativePlaybackEnded(NativePlaybackEnd(route(item),host.launchId-1,host.nativeGeneration,10_000,10_000))
            assertTrue(results.none {it.first.id==seek.id})
            native.events.ended()
            host.finish(priorityStop=true)
        }
        adapter.command(seek)
        assertNull(host.activeRoute)
        assertEquals(CommandResult.Ok,results.single {it.first.id==seek.id}.second)
        at=10_000_000;adapter.sample(null);adapter.tick()
        assertEquals(1,results.count {it.first.id==seek.id})
        adapter.command(seek)
        assertEquals(CommandResult.Ok,results.last().second)
        assertEquals(1,native.seekPositions.size)
    }

    @Test fun overshootSeekUsesFreshNativeDurationButStaleLaunchSampleCannotAcknowledge()=runTest(dispatcher) {
        val host=host(backgroundScope,native=true);val session=id();val item=Item(id(),Kind.VIDEO)
        val clock=RemoteClock(connection,boot).also { it.observe(0u,0u,0u,0) };var at=0L;var stale=false;var position=0L
        val results=mutableListOf<Pair<Command,CommandResult>>()
        val adapter=RemoteAdapter(host,backgroundScope,{clock},{connection},{boot},{at},{admitted(host,route(it))},{},{c,r->results+=c to r},
            deviceState("fixture",true,false,1_000_000u,null),sampleFacts={
                OrdinaryPlaybackFacts(host.launchId-if(stale) 1 else 0,item.id,at,at,0,position,true,false,false,true,1f,1f,null,10_000_000)
            })
        adapter.command(load(session,item,Role.LEADER));runCurrent();at=1;adapter.sample(null)
        val seek=Command(id(),null,CommandBody.Control(session,Action.Seek(item.id,30_000_000u)))
        adapter.command(seek);position=10_000_000;stale=true;at=2;adapter.sample(null)
        assertTrue(results.none {it.first.id==seek.id})
        stale=false;at=3;adapter.sample(null)
        assertEquals(CommandResult.Ok,results.single {it.first.id==seek.id}.second)
    }

    private fun playerPort(host: PlaybackSessionHost, resolve: suspend (PartyMedia) -> PlaybackRouteContract?) =
        PartyPlayback(resolve) { route, current, complete ->
            if (current() && host.launch(route, startPaused = true, origin = PlaybackInputOrigin.Receiver)) {
                complete(null)
                true
            } else false
        }

    private fun screens() = listOf(
        PartyMember(id(), "Host", "Desktop", PartyHealth.READY, true, false, false),
        PartyMember(id(), "Guest", "Android", PartyHealth.LOADING, false, false, true),
    )

    @Test fun openingAChannelWaitsForWelcomeThenJoinsTheExactSceneAndRespectsControls() = runTest(dispatcher) {
        for (shared in listOf(false, true)) {
            val host = host(backgroundScope, native = true)
            val sent = mutableListOf<ClientFrame.Intent>()
            val channel = id()
            val occurrence = id()
            val media = PartyMedia(id(), id(), false, "Movie", 60_000_000u)
            val programme = PartyProgramme(occurrence, "Lineup", 1u, emptyList(), false,
                ChannelLink(channel, false, shared))
            val room = PartySnapshot(id(), media, programme, null, screens(), shared, false,
                PlaybackTimeline(boot, 0u, 18_000_000u, 0), 1u, 1u)
            val adapter = adapter(host, backgroundScope) { error("Unexpected handoff") }
            val party = WatchParty(host, backgroundScope, { null }, { 0L }, playerPort(host) {
                PlaybackRouteContract(it.file, it.item, BrowseMediaType.Movie, 2.0, false, "synthetic")
            }, { sent.add(it as ClientFrame.Intent) }, adapter)
            adapter.party = party
            host.partyControl = party::intercept
            try {
                assertTrue(party.tune(channel, false, { true }) { error("Joined screens must leave the saved lineup alone") })
                assertTrue(sent.isEmpty())
                party.welcome(boot, 4u)
                val request = sent.single()
                assertEquals(PartyRequest.WatchChannel(channel, false), (request.intent as Intent.Party).request)
                party.receive(PartyEvent.Joined(request.id, room))
                runCurrent()
                assertFalse(party.panel.value)
                assertTrue(party.watching)
                assertEquals(18.0, host.activeRoute!!.startPositionSeconds!!, 0.001)
                assertEquals(occurrence, host.activeRoute!!.channelOccurrence)
                assertFalse(party.invitation)
                party.find(PartyCatalog.Channels)
                party.choose(PartyChoice.Item(PartyTarget(media.item, media.file, media.episode)), false)
                assertFalse(sent.any {
                    val command = (it.intent as Intent.Party).request
                    command is PartyRequest.Find || command is PartyRequest.Choose
                })
                assertFalse(host.dispatchControl(PlaybackControl.Previous))
                assertEquals(shared, host.dispatchControl(PlaybackControl.Next))
                val requests = sent.map { (it.intent as Intent.Party).request }
                assertEquals(if (shared) 1 else 0, requests.count { it is PartyRequest.ChannelStep })
                assertFalse(requests.any { it is PartyRequest.Join })
                party.browse()
                assertFalse(party.active)
                assertNull(host.channelControls)
                assertEquals(PartyRequest.Leave(room.room), (sent.last().intent as Intent.Party).request)
            } finally { party.close() }
        }
    }

    @Test fun onlyACurrentChannelDecisionCanStartMyOwnLineupOnce() = runTest(dispatcher) {
        val host = host(backgroundScope)
        val sent = mutableListOf<ClientFrame.Intent>()
        val party = WatchParty(host, backgroundScope, { null }, { 0L }, null,
            { sent.add(it as ClientFrame.Intent) }, adapter(host, backgroundScope) { error("Unexpected handoff") })
        try {
            party.welcome(boot, 5u)
            var launches = 0
            val channel = id()
            var current = true
            assertTrue(party.tune(channel, true, { current }) { launches++ })
            val old = sent.single()
            assertEquals(PartyRequest.WatchChannel(channel, true), (old.intent as Intent.Party).request)
            current = false
            party.receive(PartyEvent.ChannelReady(old.id, channel, false, true))
            assertEquals(0, launches)
            assertTrue(party.tune(channel, true, { true }) { idle -> assertTrue(idle); launches++ })
            val fresh = PartyEvent.ChannelReady(sent.last().id, channel, false, true)
            assertEquals(0, launches)
            party.receive(fresh)
            party.receive(fresh)
            assertEquals(1, launches)
            assertNull(party.state.value.publishing)
        } finally { party.close() }
    }

    @Test fun addedScreenHonorsTheLivePlayerAndOnlyStopsForItsOwnRemoval() = runTest(dispatcher) {
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        try {
            for ((stop, channel) in listOf(true to false, false to false, true to true)) {
                val host = host(backgroundScope, native = true)
                val media = PartyMedia(id(), id(), false, "Movie", 60_000_000u)
                val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Movie, 0.0, false, "synthetic")
                val programme = PartyProgramme(id(), if (channel) "Weekend" else null, 1u, emptyList(), false,
                    if (channel) ChannelLink(id(), true, true, nextTurn = true) else null)
                val room = PartySnapshot(id(), media, programme, null,
                    screens(), true, false, PlaybackTimeline(boot, 0u, 13_000_000u, 0), 1u, 1u)
                val sent = mutableListOf<ClientFrame.Intent>()
                val adapter = adapter(host, backgroundScope) { error("Unexpected handoff") }
                val party = WatchParty(host, backgroundScope, { clock }, { 1_000_000L }, playerPort(host) { route },
                    { sent.add(it as ClientFrame.Intent) }, adapter)
                adapter.party = party
                try {
                    party.welcome(boot, if (channel) partyProtocol() else 3u)
                    val stale = DevicePrompt(id(), null, false, DeviceSession(id(), 1u, id()))
                    party.receive(PartyEvent.PrepareDevice(stale))
                    assertEquals(PartyRequest.DeclineDevice(stale.ticket), (sent.single().intent as Intent.Party).request)
                    assertFalse(party.state.value.joining)
                    val available = DevicePrompt(id(), null, false, null)
                    party.receive(PartyEvent.PrepareDevice(available))
                    val accept = sent.last()
                    assertEquals(PartyRequest.AcceptDevice(available.ticket, null), (accept.intent as Intent.Party).request)
                    assertNull(host.activeRoute)
                    party.receive(PartyEvent.Joined(accept.id, room))
                    runCurrent()
                    assertEquals(13.0, host.activeRoute!!.startPositionSeconds!!, .001)
                    if (channel) {
                        assertEquals(programme.occurrence, host.activeRoute!!.channelOccurrence)
                        assertTrue(party.channelStep(false))
                        assertTrue((sent.last().intent as Intent.Party).request is PartyRequest.ChannelStep)
                        assertTrue(party.nextTurn())
                        assertEquals(PartyRequest.NextTurn(room.room, programme.occurrence!!, room.revision),
                            (sent.last().intent as Intent.Party).request)
                    } else {
                        assertFalse(party.nextTurn())
                    }
                    party.receive(PartyEvent.ReleaseDevice(room.room, room.members.first().id, true))
                    assertTrue(party.active)
                    assertNotNull(host.activeRoute)
                    party.receive(PartyEvent.ReleaseDevice(room.room, room.members.last().id, stop))
                    runCurrent()
                    assertFalse(party.active)
                    assertEquals(stop, host.activeRoute == null)
                } finally {
                    party.close()
                }
            }
        } finally {
            clock.close()
        }
    }

    @Test fun watchPartyJoinsAtRoomPositionAndRoutesOnlyGroupTransportThroughTheServer() = runTest(dispatcher) {
        val host = host(backgroundScope, native = true)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        var now = 1_000_000L
        var starved = false
        val media = PartyMedia(id(), id(), true, "Episode", 60_000_000u)
        val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Episode, 3.0, false, "synthetic")
        val room = PartySnapshot(id(), media, null, null, screens(), true, false,
            PlaybackTimeline(boot, 0u, 13_000_000u, 0), 4u, 10u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { now },
            { error("a party must never dispatch a handoff Load") }, {}, { _, _ -> }, deviceState("guest", true, false, 1_000_000u, null),
            sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, now, now, 0,
                13_000_000L.takeUnless { starved }, false, !starved, false, true, 1f, 1f, null) })
        val party = WatchParty(host, backgroundScope, { clock }, { now }, playerPort(host) { route },
            { sent.add(it as ClientFrame.Intent) }, adapter)
        host.partyControl = party::intercept
        adapter.party = party
        try {
            party.welcome(boot, 1u)
            party.join("aBc-234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            assertEquals(13.0, host.activeRoute!!.startPositionSeconds!!, 0.001)
            now += 30_000
            adapter.sample(null)
            starved = true
            now += 30_000
            adapter.sample(null)
            assertEquals(PartyRequest.Report(room.room, 4u, PartyHealth.BUFFERING), (sent.last().intent as Intent.Party).request)
            val player = made.single()
            val seeks = player.seekPositions.size
            assertTrue(host.dispatchControl(PlaybackControl.Seek(25_000L)))
            val intent = (sent.last().intent as Intent.Party).request
            assertEquals(PartyRequest.Control(room.room, 4u, Action.Seek(media.item, 25_000_000u)), intent)
            assertEquals("No speculative native seek", seeks, player.seekPositions.size)
            val count = sent.size
            assertTrue(host.dispatchControl(PlaybackControl.Volume(.35f)))
            assertEquals(.35f, player.volume, .001f)
            party.receive(PartyEvent.Changed(room.copy(shared = false, revision = 5u, sequence = 11u)))
            assertFalse(host.dispatchControl(PlaybackControl.SetPlaying(true)))
            assertEquals(count, sent.size)
            party.disconnect()
            assertTrue(party.state.value.reconnecting)
            assertEquals("playing:false", player.nativeCalls.last())
            party.leave()
            assertFalse(party.active)
            assertTrue(host.dispatchControl(PlaybackControl.Seek(5_000)))
            assertEquals(5_000L, player.seekPositions.last())
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun aFilmOfThePartyIsTheCutThatTheOthersSee() = runTest(dispatcher) {
        val asked = mutableListOf<String>()
        val host = host(backgroundScope, native = true, asked = asked)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        val media = PartyMedia(id(), id(), false, "Movie", 60_000_000u)
        val room = PartySnapshot(id(), media, null, null, screens(), true, false, PlaybackTimeline(boot, 0u, 13_000_000u, 0), 4u, 10u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val party = WatchParty(host, backgroundScope, { clock }, { 1_000_000L }, playerPort(host) {
            PlaybackRouteContract(it.file, it.item, BrowseMediaType.Movie, 13.0, false, "synthetic")
        }, { sent.add(it as ClientFrame.Intent) }, adapter(host, backgroundScope) { error("No handoff") })
        fun together() = asked.last().contains("\"together\":true")
        try {
            party.welcome(boot, 1u)
            assertTrue(host.launch(route(Item(id(), Kind.VIDEO)))); runCurrent()
            assertFalse("Not in one yet", together())
            party.join("ABC234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            assertEquals(media.file, host.activeRoute!!.targetMediaId)
            assertTrue(together())

            party.leave()
            assertTrue(host.launch(route(Item(id(), Kind.VIDEO)))); runCurrent()
            assertFalse("Theirs alone again", together())
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun storyReplaysOnlyBindTheSettledPartyOccurrenceAndLiveClock() = runTest(dispatcher) {
        val host = host(backgroundScope, native = true)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        var now = 1_000_000L
        val media = PartyMedia(id(), id(), true, "Episode", 60_000_000u)
        val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Episode, 3.0, false, "synthetic")
        val room = PartySnapshot(id(), media, PartyProgramme(id(), null, 1u, emptyList(), false), null,
            screens().map { it.copy(health = PartyHealth.READY) }, true, false,
            PlaybackTimeline(boot, 0u, 13_000_000u, 0), 4u, 10u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { now },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("guest", true, false, 1_000_000u, null),
            sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, now, now, 0, 13_000_000L,
                false, true, false, true, 1f, 1f, null) })
        val party = WatchParty(host, backgroundScope, { clock }, { now }, playerPort(host) { route },
            { sent.add(it as ClientFrame.Intent) }, adapter)
        adapter.party = party
        try {
            party.welcome(boot, 2u)
            party.join("ABC234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            assertNull(party.storyRoom())
            now += 30_000
            adapter.sample(null)
            assertTrue(adapter.sharedObservation())
            val observed = requireNotNull(party.storyRoom())
            assertTrue(observed.matches(media.file, 13_000))
            assertEquals(observed, party.storyRoom())
            assertEquals(now, observed.clock.nowUs())
            party.receive(PartyEvent.Changed(room.copy(sequence = 11u, members = room.members.map {
                if (it.yours) it else it.copy(health = PartyHealth.RECONNECTING)
            })))
            assertNull(party.storyRoom())
            party.disconnect()
            assertFalse(adapter.sharedObservation())
            assertNull(party.storyRoom())
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun watchPartyReclaimsThePlayingOutputAndHonorsAPauseMissedWhileOffline() = runTest(dispatcher) {
        val host = host(backgroundScope, native = true)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        var now = 1_000_000L
        val media = PartyMedia(id(), id(), false, "Movie", null)
        val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Movie, 0.0, false, "synthetic")
        val room = PartySnapshot(id(), media, PartyProgramme(id(), null, 1u, emptyList(), false), null,
            screens(), true, false, PlaybackTimeline(boot, 0u, 0u, 1_000_000), 3u, 4u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { now },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("guest", true, false, 1_000_000u, null),
            sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, now, now, 0, now,
                true, false, false, true, 1f, 1f, null) })
        val party = WatchParty(host, backgroundScope, { clock }, { now }, playerPort(host) { route },
            { sent.add(it as ClientFrame.Intent) }, adapter)
        adapter.party = party
        try {
            party.welcome(boot, 2u)
            party.join("ABC234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            val launch = host.launchId
            val player = made.single()
            player.nativeCalls.clear()
            now += 30_000
            adapter.sample(null)
            for (paused in listOf(false, true)) {
                party.disconnect()
                assertTrue(party.state.value.reconnecting)
                now += 1_000_000
                adapter.sample(null)
                assertTrue(player.nativeCalls.isEmpty())
                party.welcome(boot, 2u)
                val resume = sent.last()
                assertEquals(PartyRequest.Resume(room.room), (resume.intent as Intent.Party).request)
                val latest = if (paused) room.copy(sequence = 6u, revision = 4u,
                    timeline = room.timeline.copy(ratePpm = 0, positionUs = 3_000_000u)) else room.copy(sequence = 5u)
                party.receive(PartyEvent.Joined(resume.id, latest))
                runCurrent()
                assertFalse(party.state.value.reconnecting)
                assertEquals(launch, host.launchId)
                assertSame(player, made.single())
                if (paused) assertEquals(listOf("playing:false"), player.nativeCalls)
                else {
                    now += 30_000
                    adapter.sample(null)
                    assertTrue(player.nativeCalls.isEmpty())
                }
            }
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun aRestartOfTheServerLeavesTheFilmAloneAndSaysWhatBecameOfTheParty() = runTest(dispatcher) {
        // Null is an answer about the party that has nothing to do with the restart.
        for (kept in listOf(true, false, null)) {
            val host = host(backgroundScope, native = true)
            val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
            var now = 1_000_000L
            val media = PartyMedia(id(), id(), false, "Movie", null)
            val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Movie, 0.0, false, "synthetic")
            val room = PartySnapshot(id(), media, PartyProgramme(id(), null, 1u, emptyList(), false), null,
                screens(), true, false, PlaybackTimeline(boot, 0u, 0u, 1_000_000), 30u, 40u)
            val sent = mutableListOf<ClientFrame.Intent>()
            val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { now },
                { error("No handoff") }, {}, { _, _ -> }, deviceState("guest", true, false, 1_000_000u, null),
                sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, now, now, 0, now,
                    true, false, false, true, 1f, 1f, null) })
            val party = WatchParty(host, backgroundScope, { clock }, { now }, playerPort(host) { route },
                { sent.add(it as ClientFrame.Intent) }, adapter)
            adapter.party = party
            try {
                party.welcome(boot, partyProtocol())
                party.join("ABC234")
                party.receive(PartyEvent.Joined(sent.single().id, room))
                runCurrent()
                val launch = host.launchId
                val player = made.last()
                now += 30_000
                adapter.sample(null)
                player.nativeCalls.clear()

                party.restart.begun()
                party.disconnect()
                assertEquals("The server is restarting…", party.restart.words.value)
                now += 40_000_000
                val next = id()
                party.restart.welcomed(restarted = true, together = party.active)
                party.welcome(next, if (kept == false) 7u else partyProtocol())
                if (kept == null) {
                    party.receive(PartyEvent.Refused(sent.last().id, PartyProblem.UNAVAILABLE))
                    assertNull("The server is back", party.restart.words.value)
                    assertEquals(PartyProblem.UNAVAILABLE, party.state.value.problem)
                    assertTrue("The panel says why", party.panel.value)
                    continue
                }
                if (kept) {
                    val request = sent.last()
                    val back = (request.intent as Intent.Party).request as PartyRequest.Return
                    assertEquals(room.room, back.room)
                    // The counters of the next server can be a little behind.
                    party.receive(PartyEvent.Joined(request.id, room.copy(revision = 3u, sequence = 4u,
                        timeline = PlaybackTimeline(next, 0u, 40_000_000u, 1_000_000))))
                    runCurrent()
                    assertTrue(party.watching)
                    assertEquals(3uL, party.state.value.current!!.revision)
                    assertEquals("The server restarted. You are still watching together.", party.restart.words.value)
                } else {
                    assertFalse(party.active)
                    assertEquals("The server restarted, and that ended the watch party. This screen goes on by itself.",
                        party.restart.words.value)
                }
                assertFalse(party.state.value.reconnecting)
                assertNull(party.state.value.problem)
                assertFalse("No panel covers the film", party.panel.value)
                assertEquals(launch, host.launchId)
                assertNotNull(host.activeRoute)
                assertFalse("The film plays on", player.nativeCalls.contains("playing:false"))
                advanceTimeBy(9_000)
                assertNull(party.restart.words.value)
            } finally {
                party.close()
                clock.close()
            }
        }
    }

    @Test fun watchPartyGoesOnWhenTheFilmHadToBePreparedAgain() = runTest(dispatcher) {
        val host = host(backgroundScope, native = true)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        var now = 1_000_000L
        val media = PartyMedia(id(), id(), false, "Movie", null)
        val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Movie, 0.0, false, "synthetic")
        val room = PartySnapshot(id(), media, null, null, screens(), true, false,
            PlaybackTimeline(boot, 0u, 32_000_000u, 1_000_000), 3u, 4u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { now },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("guest", true, false, 1_000_000u, null),
            sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, now, now, 0, 0,
                false, true, false, true, 1f, 1f, null) })
        val party = WatchParty(host, backgroundScope, { clock }, { now }, playerPort(host) { route },
            { sent.add(it as ClientFrame.Intent) }, adapter)
        host.partyControl = party::intercept
        host.onPreparedAgain = party::preparedAgain
        adapter.party = party
        try {
            party.welcome(boot, 1u)
            party.join("ABC234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            val player = made.single()
            now += 30_000
            adapter.sample(null)
            assertEquals("Finds the others", 1, player.seekPositions.size)

            player.events.error(PlaybackFailure(PlaybackFailureKind.VideoDecoder, "The video decoder stopped."))
            host.retry(host.launchId); runCurrent()
            assertEquals(2, player.preparations)
            now += 30_000
            party.tick()
            adapter.sample(null)
            assertTrue(party.active)
            now += 30_000
            adapter.sample(null)
            assertEquals("Finds them again", 2, player.seekPositions.size)
            assertTrue(host.dispatchControl(PlaybackControl.SetPlaying(false)))
            assertEquals(PartyRequest.Control(room.room, 3u, Action.Pause), (sent.last().intent as Intent.Party).request)
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun watchPartySystemPauseDuringCorrectionRetiresTheRemainingActionsOnThisScreen() = runTest(dispatcher) {
        val host = host(backgroundScope, native = true)
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        var now = 1_000_000L
        val media = PartyMedia(id(), id(), false, "Movie", null)
        val route = PlaybackRouteContract(media.file, media.item, BrowseMediaType.Movie, 0.0, false, "synthetic")
        val room = PartySnapshot(id(), media, null, null, screens(), true, false,
            PlaybackTimeline(boot, 0u, 32_000_000u, 1_000_000), 3u, 4u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { now },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("guest", true, false, 1_000_000u, null),
            sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, now, now, 0, 0,
                false, true, false, true, 1f, 1f, null) })
        val party = WatchParty(host, backgroundScope, { clock }, { now }, playerPort(host) { route },
            { sent.add(it as ClientFrame.Intent) }, adapter)
        host.onPartyExit = party::withdraw
        adapter.party = party
        try {
            party.welcome(boot, 1u)
            party.join("ABC234")
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            val player = made.single()
            player.nativeCalls.clear()
            player.onSeek = { player.events.systemPaused() }
            now += 30_000
            adapter.sample(null)
            assertTrue(player.nativeCalls.contains("seekTo"))
            assertFalse(party.active)
            assertEquals(PartyRequest.Leave(room.room), (sent.last().intent as Intent.Party).request)
            now += 1_000_000
            adapter.sample(null)
            assertFalse("Never restart a paused speaker", player.nativeCalls.contains("playing:true"))
            assertEquals(1f, player.volume, .001f)
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun watchPartyDelayedCreationCannotPauseAReplayOfTheSameFile() = runTest(dispatcher) {
        val host = host(backgroundScope, native = true)
        val route = route(Item(id(), Kind.VIDEO))
        val media = PartyMedia(route.logicalMediaId, route.targetMediaId, false, "Movie", null)
        val sent = mutableListOf<ClientFrame.Intent>()
        val clock = RemoteClock(connection, boot).also { it.observe(0u, 0u, 0u, 0) }
        val adapter = RemoteAdapter(host, backgroundScope, { clock }, { connection }, { boot }, { 1_000_000L },
            { error("No handoff") }, {}, { _, _ -> }, deviceState("host", true, false, 1_000_000u, null),
            sampleFacts = { OrdinaryPlaybackFacts(host.launchId, media.item, 1_000_000L, 990_000L, 0, 6_000_000,
                true, false, false, true, 1f, 1f, null) })
        val party = WatchParty(host, backgroundScope, { clock }, { 1_000_000L }, null,
            { sent.add(it as ClientFrame.Intent) }, adapter)
        adapter.party = party
        try {
            party.welcome(boot, 1u)
            val target = admitted(host, route).value
            host.launchReceived(target, 6.0, false)
            runCurrent()
            adapter.sample(null)
            party.start()
            val create = sent.single()
            assertEquals(6_000_000uL, ((create.intent as Intent.Party).request as PartyRequest.Create).positionUs)
            host.launchReceived(target, 0.0, false)
            runCurrent()
            val player = made.last()
            val before = player.nativeCalls.toList()
            val snapshot = PartySnapshot(id(), media, null, "ABC234",
                listOf(PartyMember(id(), "Host", "Android", PartyHealth.LOADING, true, true, true)),
                true, false, PlaybackTimeline(boot, 0u, 6_000_000u, 0), 1u, 1u)
            party.receive(PartyEvent.Joined(create.id, snapshot))
            assertFalse(party.active)
            assertEquals(PartyRequest.Leave(snapshot.room), (sent.last().intent as Intent.Party).request)
            assertEquals(before, player.nativeCalls)
        } finally {
            party.close()
            clock.close()
        }
    }

    @Test fun watchPartyBackKeepsTheSeatAndLateCloseCannotRetireTheNextCopy() = runTest(dispatcher) {
        val host = host(backgroundScope)
        val media = PartyMedia(id(), id(), false, "Movie", null)
        val first = PartyProgramme(id(), null, 1u, emptyList(), false)
        val room = PartySnapshot(id(), media, first, null, screens(), true, false,
            PlaybackTimeline(boot, 0u, 12_000_000u, 1_000_000), 1u, 1u)
        val sent = mutableListOf<ClientFrame.Intent>()
        val requests = mutableListOf<PartyMedia>()
        val party = WatchParty(host, backgroundScope, { null }, { 0L }, playerPort(host) {
            requests.add(it)
            PlaybackRouteContract(it.file, it.item, BrowseMediaType.Movie, 0.0, false, "synthetic")
        }, { sent.add(it as ClientFrame.Intent) }, adapter(host, backgroundScope) { error("no handoff") })
        host.onOrdinarySourceSelection = party::browse
        try {
            party.welcome(boot, 2u)
            party.joinOwn(room.room)
            party.receive(PartyEvent.Joined(sent.single().id, room))
            runCurrent()
            val old = host.launchId
            assertNotNull(host.activeRoute)
            host.finish(old)
            assertEquals(PartyRequest.Watching(room.room, first.occurrence!!, false), (sent.last().intent as Intent.Party).request)
            party.receive(PartyEvent.Changed(room.copy(sequence = 2u)))
            runCurrent()
            assertTrue(party.active && party.state.value.browsing)
            assertNull(host.activeRoute)
            party.watch()
            runCurrent()
            assertNull(host.activeRoute)
            val pending = sent.last()
            party.dismiss()
            party.receive(PartyEvent.Watching(pending.id))
            runCurrent()
            assertNull(host.activeRoute)
            assertTrue(party.active && party.state.value.browsing)
            party.watch()
            party.receive(PartyEvent.Watching(sent.last().id))
            runCurrent()
            assertEquals(12.0, host.activeRoute!!.startPositionSeconds!!, 0.001)
            val second = first.copy(occurrence = id())
            party.receive(PartyEvent.Changed(room.copy(programme = second, sequence = 3u, revision = 2u)))
            runCurrent()
            assertEquals(3, requests.size)
            host.finish(old)
            assertTrue(party.watching)
            assertNotNull(host.activeRoute)
            party.receive(PartyEvent.Changed(room.copy(media = null, programme = second.copy(occurrence = null),
                timeline = room.timeline.copy(ratePpm = 0), sequence = 4u, revision = 3u)))
            assertTrue(party.active && party.state.value.browsing && party.panel.value)
            assertNull(host.activeRoute)
            assertFalse(sent.any { (it.intent as Intent.Party).request is PartyRequest.Leave })
        } finally { party.close() }
    }

    @Test fun watchPartyDelayedAdmissionCannotReplaceANewerLocalLaunchOrPlayAnotherEdition() = runTest(dispatcher) {
        for (replaced in listOf(false, true)) {
            val host = host(backgroundScope)
            val gate = CompletableDeferred<Unit>()
            val media = PartyMedia(id(), id(), false, "Original", null)
            val room = PartySnapshot(id(), media, null, null, screens(), true, false,
                PlaybackTimeline(boot, 0u, 0u, 1_000_000), 1u, 1u)
            val requests = mutableListOf<ClientFrame.Intent>()
            val party = WatchParty(host, backgroundScope, { null }, { 0L }, playerPort(host) {
                withContext(NonCancellable) { gate.await() }
                val file = if (replaced) media.file else id()
                PlaybackRouteContract(file, media.item, BrowseMediaType.Movie, 0.0, false, "first")
            }, { requests.add(it as ClientFrame.Intent) }, adapter(host, backgroundScope) { error("no load") })
            party.welcome(boot, 1u)
            party.joinOwn(room.room)
            party.receive(PartyEvent.Joined(requests.single().id, room))
            runCurrent()
            val replacement = if (replaced) route(Item(id(), Kind.VIDEO)) else null
            if (replacement != null) host.launch(replacement)
            gate.complete(Unit)
            runCurrent()
            assertFalse(party.active)
            assertEquals(replacement, host.activeRoute)
            assertEquals(PartyRequest.Leave(room.room), (requests.last().intent as Intent.Party).request)
            party.close()
        }
    }

    private class FakePlayer(native: Boolean=false):SessionPlayer {
        val nativeCalls=mutableListOf<String>()
        val seekPositions=mutableListOf<Long>()
        var speed=1f
        var volume=1f
        var position=0L;var duration=0L
        lateinit var events: SessionPlayer.Events
        var onSeek: () -> Unit = {}
        override val media3:androidx.media3.common.Player?=if(!native) null else java.lang.reflect.Proxy.newProxyInstance(
            androidx.media3.common.Player::class.java.classLoader,arrayOf(androidx.media3.common.Player::class.java)) { self,method,args ->
            when(method.name) {
                "getPlaybackParameters" -> androidx.media3.common.PlaybackParameters(speed)
                "setPlaybackParameters" -> {speed=(args?.get(0) as androidx.media3.common.PlaybackParameters).speed;null}
                "setPlayWhenReady" -> {nativeCalls+="playing:${args?.get(0)}";null}
                "seekTo" -> {nativeCalls+="seekTo";seekPositions+=(args?.last() as Number).toLong();onSeek();null}
                "isCommandAvailable" -> true
                "getAvailableCommands" -> androidx.media3.common.Player.Commands.Builder().addAll(
                    androidx.media3.common.Player.COMMAND_PLAY_PAUSE,
                    androidx.media3.common.Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                    androidx.media3.common.Player.COMMAND_GET_VOLUME,
                    androidx.media3.common.Player.COMMAND_SET_VOLUME,
                    androidx.media3.common.Player.COMMAND_SET_SPEED_AND_PITCH).build()
                "setVolume" -> {volume=args?.get(0) as Float;null}
                "getVolume" -> volume
                "getDuration" -> duration
                "getCurrentPosition" -> position
                "getPlaybackState" -> androidx.media3.common.Player.STATE_READY
                "getPlayWhenReady","isPlaying" -> true
                "hashCode" -> System.identityHashCode(self)
                "equals" -> self===args?.get(0)
                else -> null
            }
        } as androidx.media3.common.Player
        override val positionMs get()=position
        override val durationMs get()=duration
        override val playing=false
        var preparations=0;var releases=0
        var lastPrepared: PreparedPlayback? = null
        override fun prepare(playback: PreparedPlayback) { preparations++; lastPrepared = playback }
        override fun listen(events: SessionPlayer.Events) { this.events=events }
        override fun release() { releases++ }
    }
}
