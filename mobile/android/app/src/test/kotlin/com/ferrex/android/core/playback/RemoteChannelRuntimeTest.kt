@file:OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.remote.RemoteAdapter
import com.ferrex.android.core.remote.RemoteClock
import com.ferrex.android.core.remote.deviceState
import com.ferrex.remote.core.Command
import com.ferrex.remote.core.CommandBody
import com.ferrex.remote.core.CommandResult
import com.ferrex.remote.core.ChannelSession
import com.ferrex.remote.core.ChannelKind as RemoteChannelKind
import com.ferrex.remote.core.IntentKey
import com.ferrex.remote.core.DeviceKey
import com.ferrex.remote.core.OwnerRev
import com.ferrex.remote.core.RemoteContext
import com.ferrex.remote.core.SessionId
import com.ferrex.remote.core.Start
import com.ferrex.remote.core.SubtitleMode
import com.ferrex.remote.core.TrackIntent
import com.ferrex.remote.core.remoteCommandId
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.*
import org.junit.Assert.*

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(manifest = org.robolectric.annotation.Config.NONE, sdk = [28], application = android.app.Application::class)
class RemoteChannelRuntimeTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun cleanup() { Dispatchers.resetMain() }
    @Test fun receivedChannelTrackIntentReachesAcknowledgedNativePreparation() = runTest(dispatcher) {
        val f = ChannelRuntimeControllerBindingTest.Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            f.transport.answer = { mutation -> f.transport.acknowledge(mutation, directive = true) }
            val boot = id()
            val adapter = RemoteAdapter(f.host,backgroundScope,{null},{connection},{boot}, { testScheduler.currentTime * 1000 },
                { PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) }, {}, { _, _ -> },
                deviceState("fixture", true, false, 1_000_000u, null), channels = f.binding)
            val intent = TrackIntent(SubtitleMode.OFF, "ja", null)
            adapter.command(Command(id(), null, loadChannel(id(), 1u,
                ChannelSession(CH_CHANNEL, RemoteChannelKind.PERSONAL, "Films"), Start.PLAYING, intent)))
            runCurrent()
            assertEquals(PlaybackTrackPreferences("ja", null, true, "off"), f.preparedStates.single().trackPreferences)
        } finally { f.close() }
    }
    @Test fun remoteAdapterTimeoutCancelsRealPendingResumeAndLateResponseCannotReplaceNewLocalPlay() = runTest(dispatcher) {
        val f = ChannelRuntimeControllerBindingTest.Fixture(this)
        try {
            f.binding.controller.bind(channelBinding()); runCurrent()
            val reply = CompletableDeferred<Unit>()
            f.transport.answer = { mutation ->
                if (mutation.commandKind == "resume") { reply.await(); f.transport.acknowledge(mutation, directive = true) }
                else f.transport.acknowledge(mutation)
            }
            val results = mutableListOf<CommandResult>()
            val boot = java.util.UUID.randomUUID().toString()
            val adapter = RemoteAdapter(f.host,backgroundScope,{null},{connection},{boot}, { testScheduler.currentTime * 1000 },
                { PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) }, {}, { _, result -> results += result },
                deviceState("fixture", true, false, 1_000_000u, null), channels = f.binding)
            f.host.onOrdinarySourceSelection = adapter::localSelection
            val command = Command(CH_OPERATION, null, loadChannel(
                java.util.UUID.randomUUID().toString(), 1u, ChannelSession(CH_CHANNEL, RemoteChannelKind.PERSONAL, "Evening films"), Start.PLAYING))
            adapter.command(command); runCurrent()
            assertEquals(1, f.transport.mutations.count { it.commandKind == "resume" })
            assertNull(f.host.activeRoute)
            advanceTimeBy(21_000); adapter.tick(); runCurrent()
            assertEquals("Playback request timed out.", (results.single() as CommandResult.Err).detail)
            f.ordinaryBinding = { route -> BoundPlaybackSession(null, null, null, null, { true }, {}, {}, { _, _ -> },
                preparationSource = PlaybackPreparationSource { ApiResult.Success(PreparedPlayback(route, "https://example.test/local", 0, 60)) }) }
            val local = PlaybackRouteContract("local-file", java.util.UUID.randomUUID().toString(), BrowseMediaType.Movie, 0.0, false, "source")
            assertTrue(f.host.launch(local)); runCurrent()
            val launch = f.host.launchId
            assertEquals(1, f.preparations)
            reply.complete(Unit); runCurrent()
            assertEquals(local, f.host.activeRoute); assertEquals(launch, f.host.launchId)
            assertEquals(1, f.preparations)
            val mutations = f.transport.mutations.size
            adapter.command(command); runCurrent()
            assertEquals(mutations, f.transport.mutations.size)
            assertEquals(results.first(), results.last())
            assertEquals(local, f.host.activeRoute); assertEquals(launch, f.host.launchId)
        } finally { f.close() }
    }

    private fun id()=java.util.UUID.randomUUID().toString()
    private val connection=RemoteContext("fixture",id(),1u,1u)
    private fun loadChannel(session: SessionId,ownerRev: OwnerRev,channel: ChannelSession,start: Start,trackIntent: TrackIntent?=null)=
        CommandBody.LoadChannel(trackIntent,session,ownerRev,channel,start)
    private fun key()=IntentKey(DeviceKey(id(),id()),id())
    private fun localBinding(route: PlaybackRouteContract)=BoundPlaybackSession(null,null,null,null,{true},{},{},{_,_->},
        preparationSource=PlaybackPreparationSource {ApiResult.Success(PreparedPlayback(route,"https://example.test/local",0,60))})

    @Test fun cancellationWaitsForActualOriginalResumeAndExitAndPreservesReplacement()=runTest(dispatcher) {
        for(replace in listOf(false,true)) {
            val f=ChannelRuntimeControllerBindingTest.Fixture(this)
            try {
                f.binding.controller.bind(channelBinding());runCurrent()
                val resume=CompletableDeferred<Unit>();val exit=CompletableDeferred<Unit>()
                f.transport.answer={mutation ->
                    if(mutation.commandKind=="resume") resume.await()
                    if(mutation.commandKind=="exit") exit.await()
                    f.transport.acknowledge(mutation,directive=mutation.commandKind=="resume")
                }
                val boot=id();val intent=key();val session=id()
                val channel=ChannelSession(CH_CHANNEL,RemoteChannelKind.PERSONAL,"Evening films")
                val results=mutableListOf<Pair<Command,CommandResult>>()
                val adapter=RemoteAdapter(f.host,backgroundScope,{null},{connection},{boot},{testScheduler.currentTime*1000},
                    {PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable)},{},{c,r->results+=c to r},
                    deviceState("fixture",true,false,1_000_000u,null),channels=f.binding)
                f.host.onOrdinarySourceSelection=adapter::localSelection
                val load=Command(remoteCommandId(boot,intent,"load-channel"),intent,
                    loadChannel(session,1u,channel,Start.PLAYING))
                val cancel=Command(remoteCommandId(boot,intent,"cancel-channel"),intent,CommandBody.ExitChannel(session,channel))
                adapter.command(load);runCurrent();adapter.command(cancel);runCurrent()
                assertEquals(1,f.transport.mutations.count {it.commandKind=="resume"})
                assertFalse(results.any {it.first.id==cancel.id}) // the inactive precommit mode proves nothing
                assertTrue(results.single {it.first.id==load.id}.second is CommandResult.Err)
                resume.complete(Unit);runCurrent()
                assertEquals(1,f.transport.mutations.count {it.commandKind=="exit"})
                assertFalse(results.any {it.first.id==cancel.id}) // dispatching Exit is not its receipt
                var replacement:PlaybackRouteContract?=null
                if(replace) {
                    f.ordinaryBinding=::localBinding
                    replacement=PlaybackRouteContract("local-file",id(),BrowseMediaType.Movie,0.0,false,"source")
                    assertTrue(f.host.launch(replacement));runCurrent()
                }
                val launch=f.host.launchId;val preparations=f.preparations
                exit.complete(Unit);runCurrent()
                assertNull(f.binding.controller.admittedState().mode!!.active_channel_id)
                assertEquals(replacement,f.host.activeRoute);assertEquals(launch,f.host.launchId);assertEquals(preparations,f.preparations)
                assertEquals(if(replace) true else false,results.single {it.first.id==cancel.id}.second is CommandResult.Err)
                if(!replace) assertEquals(CommandResult.Ok,results.single {it.first.id==cancel.id}.second)
                val count=f.transport.mutations.size
                adapter.command(load);runCurrent()
                assertEquals(count,f.transport.mutations.size)
                assertEquals(results.first {it.first.id==load.id}.second,results.last().second)
            } finally {f.close()}
        }
    }

    @Test fun originalSourceRestoreRequiresUnchangedExitAndCancelledFutureRestoreCannotReopen()=runTest(dispatcher) {
        for(change in listOf("unchanged","cancel","play-stop","back")) {
            val f=ChannelRuntimeControllerBindingTest.Fixture(this)
            try {
                f.start();runCurrent()
                // A later real Resume issues a new native directive/generation;
                // the generic B fixture otherwise repeats its initial ticket.
                f.transport.answer={mutation ->
                    val acknowledged=f.transport.acknowledge(mutation,directive=mutation.commandKind=="resume")
                    if(mutation.commandKind=="resume" && acknowledged is ChannelResult.Success) {
                        val value=(acknowledged.value as ChannelMutationValue.Command).value
                        val document=(value.session as ChannelSessionDocument.Personal).session
                        val generation=f.binding.controller.admittedState().mode!!.generation+1
                        val ticket=document.ticket!!.let {it.copy(ticket=it.ticket.copy(directive_id=mutation.operationId,server_generation=generation))}
                        ChannelResult.Success(ChannelMutationValue.Command(value.copy(mode=value.mode.copy(generation=generation),
                            session=ChannelSessionDocument.Personal(document.copy(ticket=ticket)),directive=ChannelDirective.Personal(ticket))))
                    } else acknowledged
                }
                val boot=id();val intent=key();val clock=RemoteClock(connection,boot).also {it.observe(0u,0u,0u,0)}
                val results=mutableListOf<Pair<Command,CommandResult>>()
                val adapter=RemoteAdapter(f.host,backgroundScope,{clock},{connection},{boot},{testScheduler.currentTime*1000+1},
                    {PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable)},{},{c,r->results+=c to r},
                    deviceState("fixture",true,false,1_000_000u,null),sampleFacts={f.host.activeRoute?.let {route ->
                        OrdinaryPlaybackFacts(f.host.launchId,route.logicalMediaId,2,1,0,700_000,true,false,false,true,1f,1f,null,1_000_000)
                    }},channels=f.binding)
                f.host.onOrdinarySourceSelection=adapter::localSelection
                adapter.sample(null)
                val source=requireNotNull(adapter.state.session);val channel=requireNotNull(source.channel)
                val exit=Command(remoteCommandId(boot,intent,"exit-channel"),intent,CommandBody.ExitChannel(source.id,channel))
                adapter.command(exit);runCurrent()
                assertEquals(CommandResult.Ok,results.single {it.first.id==exit.id}.second);assertNull(f.host.activeRoute)
                if(change=="cancel") {
                    adapter.command(Command(remoteCommandId(boot,intent,"cancel-channel"),intent,CommandBody.ExitChannel(source.id,channel)))
                    runCurrent()
                } else if(change=="play-stop") {
                    f.ordinaryBinding=::localBinding
                    assertTrue(f.host.launch(PlaybackRouteContract("local-file",id(),BrowseMediaType.Movie,0.0,false,"source")));runCurrent()
                    f.host.finish();runCurrent()
                } else if(change=="back") { f.host.finish();runCurrent() }
                val prepared=f.preparations
                val restore=Command(remoteCommandId(boot,intent,"restore-channel"),intent,
                    loadChannel(source.id,2u,channel,Start.PAUSED))
                adapter.command(restore);runCurrent()
                if(change=="unchanged") {
                    assertEquals("results=$results host=${f.host.activeRoute} input=${f.host.localMutationSequence} native=${f.host.nativeGeneration}",prepared+1,f.preparations);assertNotNull(f.host.activeRoute)
                    assertFalse(f.preparedStates.last().playWhenReady)
                } else {
                    assertEquals(change,prepared,f.preparations);assertNull(f.host.activeRoute)
                    assertTrue(results.last {it.first.id==restore.id}.second is CommandResult.Err)
                    val count=f.transport.mutations.size
                    adapter.command(restore);runCurrent();assertEquals(count,f.transport.mutations.size)
                }
            } finally {f.close()}
        }
    }

}
