package com.ferrex.android.core.remote

import android.content.Context
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.net.ConnectivityManager
import android.net.Network
import android.os.SystemClock
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.playback.BoundPlaybackTarget
import com.ferrex.android.core.playback.PlaybackAdmission
import com.ferrex.android.core.playback.PlaybackSessionHost
import com.ferrex.android.core.playback.service.PlaybackServiceConnection
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import com.ferrex.remote.core.*
import okhttp3.OkHttpClient
import java.util.UUID

/** Main-looper remote owner retained by the application/service graph. */
internal class RemoteRuntime(context: Context,private val auth: AuthManager,private val credentials: AuthInterceptor,
    private val host: PlaybackSessionHost,http: OkHttpClient,parent: CoroutineScope,admit: suspend (Item)->PlaybackAdmission<BoundPlaybackTarget>,
    private val definiteIdentityLoss: () -> Boolean = { false },
    channels: com.ferrex.android.core.playback.ChannelRemotePlaybackPort? = null,
    partyPlayback: PartyPlayback? = null,
) : AutoCloseable {
    private val scope=CoroutineScope(parent.coroutineContext+SupervisorJob(parent.coroutineContext[Job])+Dispatchers.Main.immediate)
    private val link=RemoteLink(http)
    /** This connection's boot clock (Rust); replaced at every Welcome. */
    private var clock: RemoteClock?=null
    val roster=RosterStore()
    private val _you=MutableStateFlow<DeviceKey?>(null)
    val you=_you.asStateFlow()
    val followed get() = intents.followedState
    private val _state=MutableStateFlow<DeviceState?>(null)
    val state=_state.asStateFlow()
    private var controller: DeviceKey?=null
    private var boot: Uuid=UUID(0,0).toString()
    private val run: Uuid=UUID.randomUUID().toString()
    /** Authority epoch (account/server/login) and socket generation: the Rust fences. */
    private var epoch=0uL
    private var connection=0uL
    private var linkContext: RemoteContext?=null
    private var linkDevice: DeviceKey?=null
    var qaNativeSampling=false
    var visible=false
    private var lastActive=0L
    private val reconnect = RemoteReconnect()
    private var connecting=false
    private var welcomed=false
    /** The server that answered last. Another one for the same login is a restart. */
    private var answered: Pair<DeviceKey,Uuid>?=null
    private var helloState: DeviceState? = null
    private var identity: Triple<String,String,String>?=null
    private var lastPing=0L
    /** A session the visible bar adopted on its own; it never holds the link open. */
    private var adopted: SessionId?=null
    private fun now()=SystemClock.elapsedRealtime()
    private fun nowUs()=SystemClock.elapsedRealtimeNanos()/1000
    private fun send(frame: ClientFrame): Boolean = welcomed && link.send(frame)
    val intents: IntentSender=IntentSender(::nowUs,::send,{ linkContext?.let { c -> (linkDevice ?: controller)?.let { c to it } } },{ adapter.state }) { id,outcome,state ->
        adapter.remembered(state)
        trace("intent_consumed","id" to id,"outcome" to if(outcome==IntentOutcome.Done) "Done" else "Failed")
    }
    private val audio=context.getSystemService(AudioManager::class.java)
    /** A wireless audio route reports its latency only approximately: alignment there is best effort. */
    @Volatile private var wirelessOutput=false
    private val outputs=object:AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) { refreshOutputs() }
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) { refreshOutputs() }
    }
    private fun refreshOutputs() {
        wirelessOutput=runCatching { audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).any { it.type in WIRELESS_OUTPUTS } }.getOrDefault(false)
    }
    private val adapter=RemoteAdapter(host,scope,{clock},{linkContext},{boot},::nowUs,admit,
        output={ value -> _state.value=value; if(welcomed) link.send(ClientFrame.State(value)) },
        result={ command,value -> if(welcomed) link.send(ClientFrame.Result(command.id,value)) },
        initial=deviceState(friendlyDeviceName(context),false,false,1_000_000u,null),overflow={ lost() },
        outputUncertaintyUs={ if(wirelessOutput) WIRELESS_OUTPUT_UNCERTAINTY_US else 0 },channels=channels)
    val party = WatchParty(host, scope, { clock }, ::nowUs, partyPlayback, ::send, adapter)
    private val connectivity=context.getSystemService(ConnectivityManager::class.java)
    private val network=object:ConnectivityManager.NetworkCallback() { override fun onAvailable(network: Network) { scope.launch {
        link.checkLiveness(welcomed && party.active)
        if(link.terminated) lost()
        if(!link.connected) reconnect.reset()
    } } }
    init {
        adapter.party = party
        val app = context.applicationContext
        party.installListening = { source, stream ->
            com.ferrex.android.core.playback.service.MusicOutput.start(app, source, stream, this)
        }
        host.partyControl = party::intercept
        host.sharedPlayback = { adapter.sharedPlayback }
        host.sharedObservation = { welcomed && adapter.sharedObservation() }
        host.storyRoom = { if (welcomed) party.storyRoom() else null }
        host.onPartyExit = party::browse
        host.onPreparedAgain = party::preparedAgain
        host.onOrdinarySourceSelection = { party.browse(); adapter.localSelection() }
        host.onOrdinaryDiscontinuity=adapter::discontinuity
        host.onNativePlaybackEnded = { end -> adapter.nativePlaybackEnded(end); party.ended(end) }
        runCatching { connectivity.registerDefaultNetworkCallback(network) }
        runCatching { audio.registerAudioDeviceCallback(outputs,null) }
        scope.launch {
            for(envelope in link.events) {
                if(!link.current(envelope)) continue
                recoverLoop("remote event") {
                when(val event=envelope.event) {
                RemoteLink.Event.Open -> {
                    connecting=false; link.opened()
                    helloState=adapter.state
                    link.send(ClientFrame.Hello(Hello(remoteProtocol(),groupControllerProtocol(),run,listOf(LinkRole.CONTROLLER,LinkRole.OUTPUT),if(com.ferrex.android.BuildConfig.FLAVOR=="tv") "android-tv" else "android-phone",Caps(true,false),adapter.state)))
                }
                RemoteLink.Event.Lost -> lost()
                is RemoteLink.Event.Update -> onUpdate(event.update,event.roster,event.receivedUs)
            }
                }
        }
        }
        scope.launch {
            while(isActive) {
                val healthy=recoverLoop("remote connection") {
                val device=auth.authenticatedDeviceIdentity()
                val next=device?.let { Triple(it.serverUrl,it.accountId,it.loginGeneration) }
                val definite=definiteIdentityLoss()
                if(identity!=next && (next!=null || definite)) {
                    party.reset(); party.restart.clear(); answered=null
                    link.close(); welcomed=false; connecting=false; if(identity!=null || definite) adapter.identityChanged() else adapter.reset(); roster.replace(null); _you.value=null; controller=null; intents.clear(); identity=next; reconnect.reset()
                    epoch++; linkContext=null; linkDevice=null; clock?.close(); clock=null
                }
                val now=now()
                link.checkLiveness(welcomed && party.active)
                if(link.terminated) lost()
                val foreground=PlaybackServiceConnection.isForeground
                if(!visible && adopted!=null) { if(intents.followed==adopted) intents.followed=null; adopted=null }
                val active=device!=null && (visible || foreground || party.retained || (intents.followed!=null && intents.followed!=adopted))
                if(active) lastActive=now
                val retained=device!=null && (active || now-lastActive<30_000)
                if(retained && !connecting && !link.connected && reconnect.ready(now)) {
                    credentials.accessToken?.let { token ->
                        connecting=true
                        // Rust fences this socket: Welcome must name this device, and stale callbacks drop.
                        val fence=RemoteContext(device!!.serverUrl,device.accountId,epoch,++connection)
                        val key=DeviceKey(device.accountId,device.clientDeviceId)
                        linkContext=fence; linkDevice=key
                        link.connect(device.serverUrl,token,fence,key)
                    }
                } else if(!retained) {
                    if(link.connected || connecting) { if(welcomed) link.send(ClientFrame.Bye); lost() }
                    // Nobody waits for the server now, so its next restart is no news.
                    answered=null
                    reconnect.reset()
                }
                // The server checks expiry before processing each frame. On
                // resume, ping under the 45s background deadline before State
                // shortens it to 15s, or a valid socket can expire mid-wake.
                // A Follow pings quickly so the clock mapping is tight while it acquires.
                val pingEvery=if(adapter.following) 250L else if(party.active) 1_000L else if(visible) 5000L else 15_000L
                if(welcomed && now-lastPing>=pingEvery) { lastPing=now; link.send(ClientFrame.Ping(nowUs().toULongUs(),clock?.rttUs())) }
                adapter.availability(device!=null && visible,!visible)
                intents.tick(roster.roster.value)
                adapter.tick()
                party.tick()
                }
                delay(if(healthy) 10 else 250) // Main-looper work: a frozen application cannot renew presence.
            }
        }
        scope.launch { while(isActive) {
            val healthy=recoverLoop("remote playback sample") { adapter.sample(roster.roster.value) }
            delay(if(healthy && party.watching) 20 else if(healthy && (adapter.shared || (com.ferrex.android.BuildConfig.DEBUG && qaNativeSampling))) 10 else 250)
        } }
    }
    /** The single main-loop entry for pushed server facts Rust already decoded and fenced. */
    internal fun onUpdate(update: RemoteUpdate,snapshot: RosterSnapshot?,receivedUs: Long) {
        when(update) {
            is RemoteUpdate.Welcome -> {
                val restarted=answered?.let { (you,old) -> you==update.you && old!=update.bootId } ?: false
                answered=update.you to update.bootId
                adapter.reset(); welcomed=true; controller=update.you; _you.value=update.you; boot=update.bootId
                // Every Welcome is fenced by the socket that carried it (connect records it first).
                // Only an update injected without a socket, as the runtime tests do, lacks one;
                // it gets a fresh connection generation of its own.
                val fence=linkContext ?: RemoteContext("",update.you.accountId,epoch,++connection).also { linkContext=it }
                clock?.close(); clock=RemoteClock(fence,boot)
                roster.replace(null); intents.reconnect(fence)
                trace("welcome","device" to update.you.clientDeviceId,"boot" to boot)
                lastPing=now(); link.send(ClientFrame.Ping(nowUs().toULongUs(),clock?.rttUs()))
                // A visibility change while waiting for Welcome was only
                // applied locally. Align the peer's deadline with our cadence.
                if(helloState != null && helloState != adapter.state) link.send(ClientFrame.State(adapter.state))
                helloState=null
                // A party that ends with the restart says so itself, right after this.
                party.restart.welcomed(restarted,party.active)
                party.welcome(boot,update.partyVersion)
            }
            is RemoteUpdate.RosterChanged -> {
                val value=snapshot ?: return
                roster.replace(value)
                intents.tick(value)
                if(com.ferrex.android.BuildConfig.DEBUG) {
                    val devices=org.json.JSONArray()
                    value.devices.forEach { device ->
                        val entry=org.json.JSONObject().put("device",device.key.clientDeviceId)
                            .put("presence",device.presence.name).put("volume_ppm",device.state.volumePpm.toLong())
                        device.state.session?.let { session ->
                            entry.put("session",session.id).put("item",session.item.id)
                                .put("role",session.role.name).put("rendering",session.rendering.name)
                                .put("owner_rev",session.ownerRev.toString())
                                .put("anchor_us",session.timeline.anchorUs.toString())
                                .put("position_us",session.timeline.positionUs.toString())
                        }
                        devices.put(entry)
                    }
                    trace("roster","boot" to value.bootId,"rev" to value.revision.toString(),"devices" to devices)
                }
            }
            is RemoteUpdate.Party -> party.receive(update.event)
            is RemoteUpdate.Command -> adapter.command(update.command)
            is RemoteUpdate.Pong -> {
                reconnect.reset()
                clock?.observe(update.c0,update.s1,update.s2,receivedUs)
            }
            is RemoteUpdate.IntentStatus -> {
                intents.status(update.id,update.status)
                trace("intent_status","id" to update.id,"status" to when(update.status) {
                    Status.Accepted -> "Accepted"
                    Status.Done -> "Done"
                    is Status.Confirm -> "Confirm"
                    is Status.Failed -> "Failed"
                })
            }
            is RemoteUpdate.Error -> {
                if(update.code==ErrorCode.SERVER_RESTARTING) party.restart.begun()
                lost()
            }
        }
        reconcileFollow()
    }
    private fun reconcileFollow() {
        if (party.active) {
            // This screen has joined as its own output. A previously adopted
            // leader must no longer own the Now Playing strip or its controls.
            if (intents.followed != null) intents.followed = null
            adopted = null
            return
        }
        // An adopted session that ended makes room for whatever plays next.
        if(adopted!=null && intents.followed==adopted && roster.roster.value?.followedLeader(adopted)==null) { intents.followed=null; adopted=null }
        if(intents.followed!=null) return
        val you=_you.value ?: return
        val current=intents.view.value
        if((current?.intent as? Intent.Play)?.mode==Mode.NOW) when(current.status) {
            // Follow only the hub-assigned natural session. The latest-value roster
            // may already describe a later local start of the exact same item.
            Status.Done -> { intents.followed=remotePlaySession(IntentKey(you,current.id)); return }
            is Status.Failed -> Unit
            else -> return
        }
        // Otherwise the visible bar shows what the account plays elsewhere, including
        // a session another controller moved off this phone.
        if(!visible || adapter.state.session!=null) return
        val snapshot = roster.roster.value ?: return
        val preferred = snapshot.playbacks(you).firstOrNull() ?: return
        val device = snapshot.devices.firstOrNull { it.key == preferred.source } ?: return
        if (you in preferred.devices || device.routing?.group != null) return
        val session = device.state.session?.id ?: return
        adopted = session
        intents.followed = session
    }
    private inline fun recoverLoop(operation: String, block: () -> Unit): Boolean = try {
        block(); true
    } catch(cancelled: CancellationException) { throw cancelled
    } catch(failure: Exception) {
        android.util.Log.e("FerrexRemote", "$operation failed; reconnecting", failure)
        lost(); false
    }
    private fun lost() {
        helloState=null
        welcomed=false; connecting=false; link.close(); roster.replace(null); reconnect.lost(now())
        // A native callback failure must not kill the connection owner itself.
        try { party.disconnect(); adapter.cancelUnpromoted() }
        catch(cancelled: CancellationException) { throw cancelled }
        catch(failure: Exception) { android.util.Log.e("FerrexRemote", "Remote playback cleanup failed", failure) }
    }
    fun captureSeriesContinuation(expectedLaunch: Long, route: com.ferrex.android.core.playback.PlaybackRouteContract) = adapter.captureSeriesContinuation(expectedLaunch,route)
    fun publishQueue(route: com.ferrex.android.core.playback.PlaybackRouteContract, items: List<Item>) = adapter.publishQueue(route,items)
    fun attachCatalog(output: CatalogOutput) = adapter.attachCatalog(output)
    fun detachCatalog(output: CatalogOutput) = adapter.detachCatalog(output)
    fun follow(session: SessionId) { intents.followed=session }
    /** This target belongs to this press only; ordinary Play is always local. */
    fun play(to: DeviceKey,item: Item,from: From=From.Start): Boolean =
        submit(Intent.Play(to,item,from,Mode.NOW,false))
    fun move(session: SessionId,to: DeviceKey): Boolean = submit(Intent.Move(session,to,false))
    /** The followed session's position now, through this boot's clock (two crossings, UI rate). */
    fun positionUs(session: Session): Long? = positionUs(session.timeline)
    fun positionUs(timeline: PlaybackTimeline): Long? = clock?.estimate(nowUs())?.let { remoteTimelinePosition(timeline,it.serverUs).toLongUs() }
    fun seekBy(session: Session,deltaUs: Long) {
        val position=positionUs(session) ?: return
        control(session.id,Action.Seek(session.item.id,(position+deltaUs).toULongUs()))
    }
    fun control(session: SessionId,action: Action) { submit(Intent.Control(session,action)) }
    fun volume(device: DeviceKey,ppm: UInt) { submit(Intent.Volume(device,ppm)) }
    fun confirm() { intents.view.value?.let { trace("intent_confirm","id" to it.id) };intents.confirm() }
    fun cancel() { intents.cancel() }
    private fun submit(intent: Intent): Boolean {
        val id=intents.submit(intent) ?: return false
        trace("intent_submit","id" to id,"intent" to intent.toString())
        return true
    }
    private fun trace(event: String,vararg fields: Pair<String,Any?>) {
        if(!com.ferrex.android.BuildConfig.DEBUG) return
        val value=org.json.JSONObject().put("event",event).put("local_us",nowUs())
        _you.value?.let { value.put("controller",it.clientDeviceId) }
        fields.forEach { (key,item) -> value.put(key,item ?: org.json.JSONObject.NULL) }
        android.util.Log.d("FerrexRemote",value.toString())
    }
    override fun close() {
        adapter.detachCatalog(revoked = true)
        host.partyControl = null
        host.sharedPlayback = { false }
        host.sharedObservation = { false }
        host.storyRoom = { null }
        host.onPartyExit = {}
        host.onPreparedAgain = {}
        party.close()
        adapter.party = null
        host.onOrdinarySourceSelection = {}
        host.onOrdinaryDiscontinuity = {}
        host.onNativePlaybackEnded = {}
        link.close()
        adapter.cancelUnpromoted()
        clock?.close()
        clock = null
        runCatching { connectivity.unregisterNetworkCallback(network) }
        runCatching { audio.unregisterAudioDeviceCallback(outputs) }
        scope.cancel()
    }
}

/** Connected outputs that take media audio by default and report latency approximately. */
private val WIRELESS_OUTPUTS=setOf(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,AudioDeviceInfo.TYPE_BLE_HEADSET,
    AudioDeviceInfo.TYPE_BLE_SPEAKER,AudioDeviceInfo.TYPE_BLE_BROADCAST,AudioDeviceInfo.TYPE_HEARING_AID)
/** Above SYNC_US: a follower on such a route completes at best alignment rather than claim proof. */
private const val WIRELESS_OUTPUT_UNCERTAINTY_US=25_000L

internal fun friendlyDeviceName(context: Context): String = runCatching {
    android.provider.Settings.Global.getString(context.contentResolver, "device_name")
}.getOrNull()?.trim()?.takeIf { it.isNotEmpty() }?.take(128)
    ?: android.os.Build.MODEL.trim().take(128).ifEmpty { if(com.ferrex.android.BuildConfig.FLAVOR=="tv") "Android TV" else "Android phone" }
