package com.ferrex.android.core.remote

import android.content.Context
import com.ferrex.android.core.api.*
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.auth.EncryptedAuthStorage
import com.ferrex.android.core.playback.*
import com.ferrex.remote.core.*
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
@Config(manifest = Config.NONE, sdk = [28], application = android.app.Application::class)
@OptIn(ExperimentalCoroutinesApi::class)
class RemoteRuntimeProjectionTest {
    private val dispatcher=StandardTestDispatcher()
    private fun id()=UUID.randomUUID().toString()
    @Before fun main() { Dispatchers.setMain(dispatcher) }
    @After fun close() { Dispatchers.resetMain() }

    @Test fun newPlayReplacesTheFollowUsedByTheActualControllerUi()=runTest(dispatcher) {
        val context=RuntimeEnvironment.getApplication()
        val http=OkHttpClient()
        val config=ServerConfig()
        val credentials=AuthInterceptor()
        val storage=EncryptedAuthStorage { context.getSharedPreferences("runtime-projection",Context.MODE_PRIVATE) }
        val auth=AuthManager(FerrexApiClient(http,config),storage,config,credentials,
            TokenRefreshAuthenticator(config,credentials),"Synthetic phone","test",commandScope=backgroundScope)
        val host=PlaybackSessionHost(bind={ error("controller-only trace has no local launch") },
            changes=MutableStateFlow(Unit),makePlayer={ error("controller-only trace has no player") },ownerScope=backgroundScope)
        val runtime=RemoteRuntime(context,auth,credentials,host,http,backgroundScope,admit={ PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) })
        try {
            // Keep the transport quiescent: submitting over an outage still replaces
            // the previous controller interaction before any server result arrives.
            val old=id()
            val you=DeviceKey(id(),id())
            val target=DeviceKey(you.accountId,id())
            runtime.onUpdate(RemoteUpdate.Welcome(you,id(),0u,null),null,0)
            runtime.follow(old)
            assertEquals(old,runtime.followed.value)
            assertTrue(runtime.play(target,Item(id(),Kind.VIDEO)))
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
            TokenRefreshAuthenticator(config,credentials),"Synthetic phone","test",commandScope=backgroundScope)
        val host=PlaybackSessionHost(bind={ error("no local launch") },changes=MutableStateFlow(Unit),makePlayer={ error("no native player") },ownerScope=backgroundScope)
        return Fixture(RemoteRuntime(context,auth,credentials,host,http,backgroundScope,admit={ PlaybackAdmission.Refused(PlaybackAdmissionFailure.TargetUnavailable) }),host,http)
    }
    private fun session(item: Item)=session(id(),1u,item,Rendering.PLAYING,PlaybackTimeline(id(),0u,0u,1_000_000))
    private fun device(key: DeviceKey,session: Session,volume: UInt=700_000u,receipts: List<Remembered> = emptyList())=
        Device(key,Presence.ONLINE,Caps(true,false),deviceState("Synthetic device",true,false,volume,session,receipts),null,"desktop",null)
    private fun RemoteRuntime.welcome(you: DeviceKey,boot: Uuid)=onUpdate(RemoteUpdate.Welcome(you,boot,0u,null),null,0)
    private fun RemoteRuntime.roster(value: RosterSnapshot)=onUpdate(RemoteUpdate.RosterChanged(value.bootId,value.revision,value.devices.size.toULong()),value,0)
    private fun RemoteRuntime.status(id: Uuid,status: Status)=onUpdate(RemoteUpdate.IntentStatus(id,status),null,0)
    @Test fun aRestartOfTheServerIsNewsToWhoeverWasConnected()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val boot=id()
            fun words()=r.party.restart.words.value
            r.welcome(you,boot);assertNull(words())
            // An interrupted connection to the same server is no restart.
            r.welcome(you,boot);assertNull(words())
            r.onUpdate(RemoteUpdate.Error(ErrorCode.SERVER_RESTARTING),null,0)
            assertEquals("The server is restarting…",words())
            r.welcome(you,id());assertEquals("The server restarted.",words())
            // Neither is another server, or another account.
            r.welcome(DeviceKey(id(),id()),id());assertNull(words())
        }
    }
    @Test fun currentPlayFollowUsesAssignedSessionAcrossRosterStatusOrders()=runTest(dispatcher) {
        for(rosterFirst in listOf(true,false)) fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val target=DeviceKey(you.accountId,id());val boot=id()
            r.welcome(you,boot);r.follow(id())
            val item=Item(id(),Kind.VIDEO);assertTrue(r.play(target,item));val request=r.intents.view.value!!
            val rendered=session(item).copy(id=remotePlaySession(IntentKey(you,request.id)))
            val old=RosterSnapshot(boot,1u,listOf(device(target,session(item))))
            r.roster((old));assertNull(r.followed.value)
            val factual=old.copy(revision=2u,devices=listOf(device(target,rendered,receipts=listOf(Remembered(IntentKey(you,request.id),IntentOutcome.Done)))))
            if(rosterFirst) r.roster((factual))
            r.status(request.id,Status.Done)
            if(!rosterFirst) { assertEquals(rendered.id,r.followed.value);r.roster((factual)) }
            assertEquals(rendered.id,r.followed.value)
            val manuallyFollowed=id();r.follow(manuallyFollowed)
            r.roster((factual.copy(revision=3u)))
            r.status(request.id,Status.Done)
            assertEquals(manuallyFollowed,r.followed.value)
        }
    }
    @Test fun moveConfirmationAndFailureKeepActualLeaderLabelAndVolume()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val a=DeviceKey(you.accountId,id());val b=DeviceKey(you.accountId,id());val boot=id()
            val source=session(Item(id(),Kind.VIDEO));val busy=session(Item(id(),Kind.VIDEO))
            r.welcome(you,boot)
            val before=RosterSnapshot(boot,1u,listOf(device(a,source,300_000u),device(b,busy,900_000u)))
            r.roster((before));r.follow(source.id)
            r.control(source.id,Action.Pause);val oldControl=r.intents.view.value!!.id
            assertTrue(r.move(source.id,b));val move=r.intents.view.value!!.id
            r.status(move,Status.Confirm(busy.id))
            r.status(oldControl,Status.Done)
            assertEquals(source.id,r.followed.value);assertTrue(r.intents.view.value!!.status is Status.Confirm)
            val ownerBefore=r.roster.roster.value!!.followedLeader(r.followed.value)!!
            assertEquals(a,ownerBefore.key);assertEquals(300_000u,ownerBefore.state.volumePpm)
            r.status(move,Status.Failed(FailedReason.Timeout))
            assertEquals(a,r.roster.roster.value!!.followedLeader(r.followed.value)!!.key)
            assertTrue(r.move(source.id,b));val retry=r.intents.view.value!!.id
            r.status(retry,Status.Done)
            assertEquals(a,r.roster.roster.value!!.followedLeader(r.followed.value)!!.key)
            val promoted=before.copy(revision=2u,devices=listOf(device(a,source),device(b,source.copy(ownerRev=2u),800_000u)))
            r.roster((promoted))
            val ownerAfter=r.roster.roster.value!!.followedLeader(r.followed.value)!!
            assertEquals(b,ownerAfter.key);assertEquals(800_000u,ownerAfter.state.volumePpm)
        }
    }
    @Test fun olderMoveDoneCannotRestoreUiFollowDuringNewPlay()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val b=DeviceKey(you.accountId,id());val boot=id();val old=id()
            r.welcome(you,boot)
            assertTrue(r.move(old,b));val move=r.intents.view.value!!.id
            assertEquals(old,r.followed.value)
            assertTrue(r.play(b,Item(id(),Kind.VIDEO)));val play=r.intents.view.value!!.id
            r.status(move,Status.Done)
            assertNull(r.followed.value);assertEquals(play,r.intents.view.value!!.id)
        }
    }

    @Test fun completedPlayCannotFollowUnrelatedLocalSessionWithTheSameItem()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime
            val you=DeviceKey(id(),id());val target=DeviceKey(you.accountId,id());val boot=id()
            r.welcome(you,boot)
            val item=Item(id(),Kind.VIDEO);assertTrue(r.play(target,item));val request=r.intents.view.value!!
            // Remote Play completed, then a local start of the same item created a
            // different continuous session. The latest-value roster coalesced the
            // intermediate renderer report, while device command history remains.
            val unrelatedLocal=session(item)
            val latest=RosterSnapshot(boot,3u,listOf(device(target,unrelatedLocal,
                receipts=listOf(Remembered(IntentKey(you,request.id),IntentOutcome.Done)))))
            r.status(request.id,Status.Done)
            r.roster((latest))
            assertNotEquals("an old Done receipt cannot bind a new local session merely by item equality",unrelatedLocal.id,r.followed.value)
        }
    }

    @Test fun assignedSessionSurvivesCoalescedSameItemLocalReplacement()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val target=DeviceKey(you.accountId,id());val boot=id()
            r.welcome(you,boot)
            val item=Item(id(),Kind.VIDEO);assertTrue(r.play(target,item));val request=r.intents.view.value!!
            val assigned=remotePlaySession(IntentKey(you,request.id));val unrelated=session(item)
            val latest=RosterSnapshot(boot,3u,listOf(device(target,unrelated,
                receipts=listOf(Remembered(IntentKey(you,request.id),IntentOutcome.Done)))))
            r.roster((latest))
            r.status(request.id,Status.Done)
            assertEquals(assigned,r.followed.value)
            assertNull(r.roster.roster.value!!.followedLeader(r.followed.value))
            assertNotEquals(unrelated.id,r.followed.value)
            assertTrue(r.play(target,item));val next=r.intents.view.value!!.id
            r.status(request.id,Status.Done)
            assertNull(r.followed.value);assertEquals(next,r.intents.view.value!!.id)
        }
    }

    @Test fun queueNextPreservesFollowAndDoesNotInventANewSession()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val target=DeviceKey(you.accountId,id());val boot=id();val followed=id()
            r.welcome(you,boot);r.follow(followed)
            val request=r.intents.submit(Intent.Play(target,Item(id(),Kind.VIDEO),From.Start,Mode.NEXT,false))!!
            assertEquals(followed,r.followed.value)
            r.status(request,Status.Done)
            assertEquals(followed,r.followed.value)
            r.follow(id());val manual=r.followed.value
            r.status(request,Status.Done)
            assertEquals(manual,r.followed.value)
        }
    }

    @Test fun visibleIdleControllerFollowsTheNewestSessionPlayingElsewhere()=runTest(dispatcher) {
        fixture().use { f ->
            val r=f.runtime;val you=DeviceKey(id(),id());val a=DeviceKey(you.accountId,id());val b=DeviceKey(you.accountId,id());val boot=id()
            val older=session(Item(id(),Kind.VIDEO));val newer=session(Item(id(),Kind.VIDEO)).copy(ownerRev=5u)
            val roster=RosterSnapshot(boot,1u,listOf(device(a,older),device(b,newer)))
            r.welcome(you,boot)
            r.roster((roster));assertNull("a hidden controller does not adopt sessions",r.followed.value)
            r.visible=true
            assertTrue(r.play(b,Item(id(),Kind.VIDEO)))
            r.roster((roster.copy(revision=2u)));assertNull("a pending Play decides what is followed",r.followed.value)
            r.status(r.intents.view.value!!.id,Status.Failed(FailedReason.Timeout))
            assertEquals(newer.id,r.followed.value)
            // The adopted session ends: the bar moves on to what still plays.
            r.roster((roster.copy(revision=3u,devices=listOf(device(a,older)))))
            assertEquals(older.id,r.followed.value)
        }
    }
}
