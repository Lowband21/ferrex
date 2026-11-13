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
import kotlinx.serialization.encodeToString
import kotlinx.serialization.decodeFromString
import okhttp3.OkHttpClient
import java.util.UUID

/** Main-looper remote owner retained by the application/service graph. */
internal class RemoteRuntime(context: Context,private val auth: AuthManager,private val credentials: AuthInterceptor,
    private val host: PlaybackSessionHost,http: OkHttpClient,parent: CoroutineScope,admit: suspend (Item)->PlaybackAdmission<BoundPlaybackTarget>,
    private val definiteIdentityLoss: () -> Boolean = { false },
    channels: com.ferrex.android.core.playback.ChannelRemotePlaybackPort? = null) : AutoCloseable {
    private val scope=CoroutineScope(parent.coroutineContext+SupervisorJob(parent.coroutineContext[Job])+Dispatchers.Main.immediate)
    private val link=RemoteLink(http)
    private val clock=RemoteClock()
    val roster=RosterStore()
    private val _you=MutableStateFlow<DeviceKey?>(null)
    val you=_you.asStateFlow()
    val followed get() = intents.followedState
    private val _state=MutableStateFlow<DeviceState?>(null)
    val state=_state.asStateFlow()
    private var controller: DeviceKey?=null
    private var boot=Id(UUID(0,0).toString())
    private val run=Id(UUID.randomUUID().toString())
    var qaNativeSampling=false
    var visible=false
    private var lastActive=0L
    private var retryAt=0L
    private var connecting=false
    private var welcomed=false
    private var identity: Triple<String,String,String>?=null
    private var lastPing=0L
    /** A session the visible bar adopted on its own; it never holds the link open. */
    private var adopted: Id?=null
    private fun now()=SystemClock.elapsedRealtime()
    private fun nowUs()=SystemClock.elapsedRealtimeNanos()/1000
    private fun send(frame: ClientFrame): Boolean = welcomed && link.send(frame)
    val intents: IntentSender=IntentSender(::now,::send) { id,outcome ->
        controller?.let { adapter.remember(Remembered(IntentKey(it,id),outcome)) }
        trace("intent_consumed","id" to id.value,"outcome" to if(outcome==IntentOutcome.Done) "Done" else "Failed")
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
    private val adapter=RemoteAdapter(host,scope,clock,{boot},::nowUs,admit,
        output={ value -> _state.value=value; if(welcomed) link.send(ClientFrame.State(value)) },
        result={ command,value -> if(welcomed) link.send(ClientFrame.Result(ResultPayload(command.id,value))) },
        initial=DeviceState(friendlyDeviceName(context),false,false,1_000_000u,null),overflow={ lost() },
        outputUncertaintyUs={ if(wirelessOutput) WIRELESS_OUTPUT_UNCERTAINTY_US else 0 },channels=channels)
    private val connectivity=context.getSystemService(ConnectivityManager::class.java)
    private val network=object:ConnectivityManager.NetworkCallback() { override fun onAvailable(network: Network) { scope.launch {
        link.checkLiveness()
        if(link.terminated) lost()
        if(!link.connected) retryAt=0L
    } } }
    init {
        host.onOrdinarySourceSelection=adapter::localSelection
        host.onOrdinaryDiscontinuity=adapter::discontinuity
        host.onNativePlaybackEnded=adapter::nativePlaybackEnded
        runCatching { connectivity.registerDefaultNetworkCallback(network) }
        runCatching { audio.registerAudioDeviceCallback(outputs,null) }
        scope.launch {
            for(envelope in link.events) {
                if(!link.current(envelope)) continue
                recoverLoop("remote event") {
                when(val event=envelope.event) {
                RemoteLink.Event.Open -> {
                    connecting=false; link.opened()
                    link.send(ClientFrame.Hello(HelloPayload(1u,run,listOf(LinkRole.Controller,LinkRole.Output),if(com.ferrex.android.BuildConfig.FLAVOR=="tv") "android-tv" else "android-phone",Caps(true,false),adapter.state)))
                }
                RemoteLink.Event.Lost -> lost()
                is RemoteLink.Event.Frame -> onFrame(event.frame,event.receivedUs)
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
                    link.close(); welcomed=false; connecting=false; if(identity!=null || definite) adapter.identityChanged() else adapter.reset(); roster.replace(null); _you.value=null; controller=null; intents.clear(); identity=next; retryAt=0L
                }
                val now=now()
                link.checkLiveness()
                if(link.terminated) lost()
                val foreground=PlaybackServiceConnection.isForeground
                if(!visible && adopted!=null) { if(intents.followed==adopted) intents.followed=null; adopted=null }
                val active=device!=null && (visible || foreground || (intents.followed!=null && intents.followed!=adopted))
                if(active) lastActive=now
                val retained=device!=null && (active || now-lastActive<30_000)
                if(retained && !connecting && !link.connected && now>=retryAt) {
                    credentials.accessToken?.let { connecting=true; retryAt=now+1000; link.connect(device!!.serverUrl,it) }
                } else if(!retained && (link.connected || connecting)) { if(welcomed) link.send(ClientFrame.Bye); link.close(); lost() }
                adapter.availability(device!=null && visible,!visible)
                // A Follow pings quickly so the clock mapping is tight while it acquires.
                val pingEvery=if(adapter.following) 250L else if(visible) 5000L else 15_000L
                if(welcomed && now-lastPing>=pingEvery) { lastPing=now; link.send(ClientFrame.Ping(PingPayload(nowUs().toULong(),clock.rttUs()))) }
                intents.tick(roster.roster.value)
                adapter.tick()
                }
                delay(if(healthy) 10 else 250) // Main-looper work: a frozen application cannot renew presence.
            }
        }
        scope.launch { while(isActive) {
            val healthy=recoverLoop("remote playback sample") { adapter.sample(roster.roster.value) }
            delay(if(healthy && (adapter.shared || (com.ferrex.android.BuildConfig.DEBUG && qaNativeSampling))) 10 else 250)
        } }
    }
    /** The single main-loop entry for already-decoded pushed server facts. */
    internal fun onFrame(frame: ServerFrame,receivedUs: Long) {
        when(frame) {
            is ServerFrame.Welcome -> {
                adapter.reset(); welcomed=true; controller=frame.value.you; _you.value=frame.value.you; boot=frame.value.boot_id; clock.reset(boot); roster.replace(null); intents.reconnect()
                trace("welcome","device" to frame.value.you.client_device_id.value,"boot" to boot.value)
                lastPing=now(); link.send(ClientFrame.Ping(PingPayload(nowUs().toULong(),clock.rttUs())))
            }
            is ServerFrame.Roster -> {
                roster.replace(frame.value)
                intents.tick(frame.value)
                if(com.ferrex.android.BuildConfig.DEBUG) {
                    val devices=org.json.JSONArray()
                    frame.value.devices.forEach { device ->
                        val value=org.json.JSONObject().put("device",device.key.client_device_id.value)
                            .put("presence",device.presence.name).put("volume_ppm",device.state.volume_ppm.toLong())
                        device.state.session?.let { session ->
                            value.put("session",session.id.value).put("item",session.item.id.value)
                                .put("role",session.role.name).put("rendering",session.rendering.name)
                                .put("owner_rev",session.owner_rev.value.toString())
                                .put("anchor_us",session.timeline.anchor_us.toString())
                                .put("position_us",session.timeline.position_us.toString())
                        }
                        devices.put(value)
                    }
                    trace("roster","boot" to frame.value.boot_id.value,"rev" to frame.value.rev.toString(),"devices" to devices)
                }
            }
            is ServerFrame.Command -> adapter.command(frame.value)
            is ServerFrame.Pong -> frame.value.let { clock.observe(boot,it.c0.toLong(),it.s1.toLong(),it.s2.toLong(),receivedUs) }
            is ServerFrame.IntentStatus -> {
                intents.status(frame.value.id,frame.value.status)
                trace("intent_status","id" to frame.value.id.value,"status" to when(frame.value.status) {
                    Status.Accepted -> "Accepted"
                    Status.Done -> "Done"
                    is Status.Confirm -> "Confirm"
                    is Status.Failed -> "Failed"
                })
            }
            is ServerFrame.Error -> lost()
        }
        reconcileFollow()
    }
    private fun reconcileFollow() {
        // An adopted session that ended makes room for whatever plays next.
        if(adopted!=null && intents.followed==adopted && roster.roster.value?.followedLeader(adopted)==null) { intents.followed=null; adopted=null }
        if(intents.followed!=null) return
        val you=_you.value ?: return
        val current=intents.view.value
        if((current?.intent as? Intent.Play)?.value?.mode==Mode.Now) when(current.status) {
            // Follow only the hub-assigned natural session. The latest-value roster
            // may already describe a later local start of the exact same item.
            Status.Done -> { intents.followed=assignedPlaySession(you,current.id); return }
            is Status.Failed -> Unit
            else -> return
        }
        // Otherwise the visible bar shows what the account plays elsewhere, including
        // a session another controller moved off this phone.
        if(!visible || adapter.state.session!=null) return
        val newest=roster.roster.value?.devices.orEmpty()
            .filter { it.key!=you && it.presence!=Presence.Offline }
            .mapNotNull { device -> device.state.session?.takeIf { it.role==Role.Leader } }
            .maxByOrNull { it.owner_rev.value }?.id ?: return
        adopted=newest; intents.followed=newest
    }
    private inline fun recoverLoop(operation: String, block: () -> Unit): Boolean = try {
        block(); true
    } catch(cancelled: CancellationException) { throw cancelled
    } catch(failure: Exception) {
        android.util.Log.e("FerrexRemote", "$operation failed; reconnecting", failure)
        lost(); false
    }
    private fun lost() {
        welcomed=false; connecting=false; link.close(); roster.replace(null); retryAt=now()+250
        // A native callback failure must not kill the connection owner itself.
        try { adapter.cancelUnpromoted() }
        catch(cancelled: CancellationException) { throw cancelled }
        catch(failure: Exception) { android.util.Log.e("FerrexRemote", "Remote playback cleanup failed", failure) }
    }
    fun captureSeriesContinuation(expectedLaunch: Long, route: com.ferrex.android.core.playback.PlaybackRouteContract) = adapter.captureSeriesContinuation(expectedLaunch,route)
    fun publishQueue(route: com.ferrex.android.core.playback.PlaybackRouteContract, items: List<Item>) = adapter.publishQueue(route,items)
    fun follow(session: Id) { intents.followed=session }
    /** This target belongs to this press only; ordinary Play is always local. */
    fun play(to: DeviceKey,item: Item,from: From=From.Start): Boolean =
        submit(Intent.Play(PlayIntent(to,item,from,Mode.Now,false)))
    fun move(session: Id,to: DeviceKey): Boolean {
        val submitted=submit(Intent.Move(MoveIntent(session,to,false)))
        return submitted
    }
    fun positionUs(session: Session): Long? = clock.server(nowUs())?.let { session.timeline.positionAt(it) }
    fun seekBy(session: Session,deltaUs: Long) {
        val server=clock.server(nowUs()) ?: return
        control(session.id,Action.Seek(Seek(session.item.id,(session.timeline.positionAt(server)+deltaUs).coerceAtLeast(0).toULong())))
    }
    fun control(session: Id,action: Action) { submit(Intent.Control(Control(session,action))) }
    fun volume(device: DeviceKey,ppm: UInt) { submit(Intent.Volume(VolumeIntent(device,ppm))) }
    fun confirm() { intents.view.value?.let { trace("intent_confirm","id" to it.id.value) };intents.confirm() }
    fun cancel() { intents.cancel() }
    private fun submit(intent: Intent): Boolean {
        val id=intents.submit(intent) ?: return false
        trace("intent_submit","id" to id.value,"intent" to RemoteWire.json.encodeToString(intent))
        return true
    }
    private fun trace(event: String,vararg fields: Pair<String,Any?>) {
        if(!com.ferrex.android.BuildConfig.DEBUG) return
        val value=org.json.JSONObject().put("event",event).put("local_us",nowUs())
        _you.value?.let { value.put("controller",it.client_device_id.value) }
        fields.forEach { (key,item) -> value.put(key,item ?: org.json.JSONObject.NULL) }
        android.util.Log.d("FerrexRemote",value.toString())
    }
    override fun close() { host.onOrdinarySourceSelection={}; host.onOrdinaryDiscontinuity={}; host.onNativePlaybackEnded={}; link.close(); adapter.cancelUnpromoted(); runCatching { connectivity.unregisterNetworkCallback(network) }; runCatching { audio.unregisterAudioDeviceCallback(outputs) }; scope.cancel() }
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
