package com.ferrex.android.core.remote

import android.content.Context
import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.EncryptedAuthStorage
import com.ferrex.android.core.playback.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import okhttp3.OkHttpClient
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.UUID

@RunWith(RobolectricTestRunner::class)
@Config(manifest=Config.NONE,sdk=[28])
@OptIn(ExperimentalCoroutinesApi::class)
class RemoteRuntimeProjectionTest {
    private val dispatcher=StandardTestDispatcher()
    private fun id()=Id(UUID.randomUUID().toString())
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun close() { Dispatchers.resetMain() }

    @Test fun newPlayReplacesTheFollowUsedByTheActualControllerUi()=runTest(dispatcher) {
        val context=RuntimeEnvironment.getApplication()
        val http=OkHttpClient()
        val config=ServerConfig()
        val credentials=AuthInterceptor()
        val storage=EncryptedAuthStorage { context.getSharedPreferences("runtime-projection",Context.MODE_PRIVATE) }
        val auth=AuthManager(FerrexApiClient(http,config),storage,config,credentials,
            TokenRefreshAuthenticator(config,credentials),"Synthetic phone","test",reconnectScope=backgroundScope)
        val host=PlaybackSessionHost(bind={ error("controller-only trace has no local launch") },
            changes=MutableStateFlow(Unit),makePlayer={ error("controller-only trace has no player") },ownerScope=backgroundScope)
        val runtime=RemoteRuntime(context,auth,credentials,host,http,backgroundScope) { PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) }
        try {
            // Keep the transport quiescent: submitting over an outage still replaces
            // the previous controller interaction before any server result arrives.
            val old=id()
            runtime.select(DeviceKey(id(),id()))
            runtime.follow(old)
            assertEquals(old,runtime.followed.value)
            assertTrue(runtime.play(Item(id(),Kind.Video)))
            assertNull("the UI StateFlow cannot retain the old followed session after a new Play",runtime.followed.value)
        } finally {
            runtime.close()
            host.close()
            http.dispatcher.executorService.shutdown()
            http.connectionPool.evictAll()
        }
    }
    private data class Fixture(val runtime: RemoteRuntime,val host: PlaybackSessionHost,val http: OkHttpClient): AutoCloseable {
        override fun close() { runtime.close();host.close();http.dispatcher.executorService.shutdown();http.connectionPool.evictAll() }
    }
    private fun TestScope.fixture(): Fixture {
        val context=RuntimeEnvironment.getApplication()
        val http=OkHttpClient();val config=ServerConfig();val credentials=AuthInterceptor()
        val auth=AuthManager(FerrexApiClient(http,config),EncryptedAuthStorage { context.getSharedPreferences("runtime-ordering",Context.MODE_PRIVATE) },config,credentials,
            TokenRefreshAuthenticator(config,credentials),"Synthetic phone","test",reconnectScope=backgroundScope)
        val host=PlaybackSessionHost(bind={ error("no local launch") },changes=MutableStateFlow(Unit),makePlayer={ error("no native player") },ownerScope=backgroundScope)
        return Fixture(RemoteRuntime(context,auth,credentials,host,http,backgroundScope) { PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) },host,http)
    }
    private fun session(item: Item)=Session(id(),OwnerRev(1u),item,Rendering.Playing,Timeline(id(),0u,0u,1_000_000))
    private fun device(key: DeviceKey,session: Session,volume: UInt=700_000u,receipts: List<Remembered> = emptyList())=
        Device(key,Presence.Online,Caps(true,false),DeviceState("Synthetic device",true,false,volume,session,receipts))
    private fun RemoteRuntime.frame(frame: ServerFrame)=onFrame(frame,0)
    @Test fun currentPlayFollowUsesAssignedSessionAcrossRosterStatusOrders()=runTest(dispatcher) {
        for(rosterFirst in listOf(true,false)) fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val target=DeviceKey(you.account_id,id());val boot=id()
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)));r.select(target);r.follow(id())
            val item=Item(id(),Kind.Video);assertTrue(r.play(item));val request=r.intents.view.value!!
            val rendered=session(item).copy(id=assignedPlaySession(you,request.id))
            val old=RosterPayload(boot,1u,listOf(device(target,session(item))))
            r.frame(ServerFrame.Roster(old));assertNull(r.followed.value)
            val factual=old.copy(rev=2u,devices=listOf(device(target,rendered,receipts=listOf(Remembered(IntentKey(you,request.id),IntentOutcome.Done)))))
            if(rosterFirst) r.frame(ServerFrame.Roster(factual))
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request.id,Status.Done)))
            if(!rosterFirst) { assertEquals(rendered.id,r.followed.value);r.frame(ServerFrame.Roster(factual)) }
            assertEquals(rendered.id,r.followed.value)
            val manuallyFollowed=id();r.follow(manuallyFollowed)
            r.frame(ServerFrame.Roster(factual.copy(rev=3u)))
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request.id,Status.Done)))
            assertEquals(manuallyFollowed,r.followed.value)
        }
    }
    @Test fun moveConfirmationAndFailureKeepActualLeaderLabelAndVolume()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val a=DeviceKey(you.account_id,id());val b=DeviceKey(you.account_id,id());val boot=id()
            val source=session(Item(id(),Kind.Video));val busy=session(Item(id(),Kind.Video))
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)))
            val before=RosterPayload(boot,1u,listOf(device(a,source,300_000u),device(b,busy,900_000u)))
            r.frame(ServerFrame.Roster(before));r.follow(source.id)
            r.control(source.id,Action.Pause);val oldControl=r.intents.view.value!!.id
            assertTrue(r.move(source.id,b));r.select(b);val move=r.intents.view.value!!.id
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(move,Status.Confirm(Confirm(busy.id)))))
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(oldControl,Status.Done)))
            assertEquals(source.id,r.followed.value);assertTrue(r.intents.view.value!!.status is Status.Confirm)
            val ownerBefore=r.roster.roster.value!!.followedLeader(r.followed.value)!!
            assertEquals(a,ownerBefore.key);assertEquals(300_000u,ownerBefore.state.volume_ppm)
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(move,Status.Failed(Failed(FailedReason.Timeout)))))
            assertEquals(a,r.roster.roster.value!!.followedLeader(r.followed.value)!!.key)
            assertTrue(r.move(source.id,b));val retry=r.intents.view.value!!.id
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(retry,Status.Done)))
            assertEquals(a,r.roster.roster.value!!.followedLeader(r.followed.value)!!.key)
            val promoted=before.copy(rev=2u,devices=listOf(device(a,source),device(b,source.copy(owner_rev=OwnerRev(2u)),800_000u)))
            r.frame(ServerFrame.Roster(promoted))
            val ownerAfter=r.roster.roster.value!!.followedLeader(r.followed.value)!!
            assertEquals(b,ownerAfter.key);assertEquals(800_000u,ownerAfter.state.volume_ppm)
        }
    }
    @Test fun olderMoveDoneCannotRestoreUiFollowDuringNewPlay()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val b=DeviceKey(you.account_id,id());val boot=id();val old=id()
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)));r.select(b)
            assertTrue(r.move(old,b));val move=r.intents.view.value!!.id
            assertEquals(old,r.followed.value)
            assertTrue(r.play(Item(id(),Kind.Video)));val play=r.intents.view.value!!.id
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(move,Status.Done)))
            assertNull(r.followed.value);assertEquals(play,r.intents.view.value!!.id)
        }
    }

    @Test fun completedPlayCannotFollowUnrelatedLocalSessionWithTheSameItem()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime
            val you=DeviceKey(id(),id());val target=DeviceKey(you.account_id,id());val boot=id()
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)));r.select(target)
            val item=Item(id(),Kind.Video);assertTrue(r.play(item));val request=r.intents.view.value!!
            // Remote Play completed, then a local start of the same item created a
            // different continuous session. The latest-value roster coalesced the
            // intermediate renderer report, while device command history remains.
            val unrelatedLocal=session(item)
            val latest=RosterPayload(boot,3u,listOf(device(target,unrelatedLocal,
                receipts=listOf(Remembered(IntentKey(you,request.id),IntentOutcome.Done)))))
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request.id,Status.Done)))
            r.frame(ServerFrame.Roster(latest))
            assertNotEquals("an old Done receipt cannot bind a new local session merely by item equality",unrelatedLocal.id,r.followed.value)
        }
    }

    @Test fun assignedSessionSurvivesCoalescedSameItemLocalReplacement()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val target=DeviceKey(you.account_id,id());val boot=id()
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)));r.select(target)
            val item=Item(id(),Kind.Video);assertTrue(r.play(item));val request=r.intents.view.value!!
            val assigned=assignedPlaySession(you,request.id);val unrelated=session(item)
            val latest=RosterPayload(boot,3u,listOf(device(target,unrelated,
                receipts=listOf(Remembered(IntentKey(you,request.id),IntentOutcome.Done)))))
            r.frame(ServerFrame.Roster(latest))
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request.id,Status.Done)))
            assertEquals(assigned,r.followed.value)
            assertNull(r.roster.roster.value!!.followedLeader(r.followed.value))
            assertNotEquals(unrelated.id,r.followed.value)
            assertTrue(r.play(item));val next=r.intents.view.value!!.id
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request.id,Status.Done)))
            assertNull(r.followed.value);assertEquals(next,r.intents.view.value!!.id)
        }
    }

    @Test fun queueNextPreservesFollowAndDoesNotInventANewSession()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val target=DeviceKey(you.account_id,id());val boot=id();val followed=id()
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)));r.select(target);r.follow(followed)
            val request=r.intents.submit(Intent.Play(PlayIntent(target,Item(id(),Kind.Video),From.Start,Mode.Next,false)))!!
            assertEquals(followed,r.followed.value)
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request,Status.Done)))
            assertEquals(followed,r.followed.value)
            r.follow(id());val manual=r.followed.value
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(request,Status.Done)))
            assertEquals(manual,r.followed.value)
        }
    }

    @Test fun visibleIdleControllerFollowsTheNewestSessionPlayingElsewhere()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val a=DeviceKey(you.account_id,id());val b=DeviceKey(you.account_id,id());val boot=id()
            val older=session(Item(id(),Kind.Video));val newer=session(Item(id(),Kind.Video)).copy(owner_rev=OwnerRev(5u))
            val roster=RosterPayload(boot,1u,listOf(device(a,older),device(b,newer)))
            r.frame(ServerFrame.Welcome(WelcomePayload(you,boot,0u)))
            r.frame(ServerFrame.Roster(roster));assertNull("a hidden controller does not adopt sessions",r.followed.value)
            r.visible=true
            assertTrue(r.play(Item(id(),Kind.Video)))
            r.frame(ServerFrame.Roster(roster.copy(rev=2u)));assertNull("a pending Play decides what is followed",r.followed.value)
            r.frame(ServerFrame.IntentStatus(IntentStatusPayload(r.intents.view.value!!.id,Status.Failed(Failed(FailedReason.Timeout)))))
            assertEquals(newer.id,r.followed.value)
            // The adopted session ends: the bar moves on to what still plays.
            r.frame(ServerFrame.Roster(roster.copy(rev=3u,devices=listOf(device(a,older)))))
            assertEquals(older.id,r.followed.value)
        }
    }
}
