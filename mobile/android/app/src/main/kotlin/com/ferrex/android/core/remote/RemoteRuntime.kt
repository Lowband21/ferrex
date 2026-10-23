package com.ferrex.android.core.remote

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.os.SystemClock
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.playback.PlaybackRouteContract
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
    private val host: PlaybackSessionHost,http: OkHttpClient,parent: CoroutineScope,route: suspend (Item)->PlaybackRouteContract?) : AutoCloseable {
    private val scope=CoroutineScope(parent.coroutineContext+SupervisorJob(parent.coroutineContext[Job])+Dispatchers.Main.immediate)
    private val link=RemoteLink(http)
    private val clock=RemoteClock()
    private val preferences=context.getSharedPreferences("remote-targets-v1",Context.MODE_PRIVATE)
    val roster=RosterStore()
    private val _you=MutableStateFlow<DeviceKey?>(null)
    val you=_you.asStateFlow()
    private val _selected=MutableStateFlow<DeviceKey?>(null)
    val selected=_selected.asStateFlow()
    val followed get() = intents.followedState
    private val _state=MutableStateFlow<DeviceState?>(null)
    val state=_state.asStateFlow()
    private var controller: DeviceKey?=null
    private var boot=Id(UUID(0,0).toString())
    private val run=Id(UUID.randomUUID().toString())
    var visible=false
    private var lastActive=0L
    private var retryAt=0L
    private var connecting=false
    private var welcomed=false
    private var identity: Triple<String,String,String>?=null
    private var lastPing=0L
    private fun now()=SystemClock.elapsedRealtime()
    private fun nowUs()=SystemClock.elapsedRealtimeNanos()/1000
    private fun send(frame: ClientFrame): Boolean = welcomed && link.send(frame)
    val intents: IntentSender=IntentSender(::now,::send) { id,outcome -> controller?.let { adapter.remember(Remembered(IntentKey(it,id),outcome)) } }
    private val adapter=RemoteAdapter(host,scope,clock,{boot},::nowUs,route,
        output={ value -> _state.value=value; if(welcomed) link.send(ClientFrame.State(value)) },
        result={ command,value -> if(welcomed) link.send(ClientFrame.Result(ResultPayload(command.id,value))) },
        initial=DeviceState(if(com.ferrex.android.BuildConfig.FLAVOR=="tv") "Ferrex TV" else "Ferrex phone",false,false,1_000_000u,null),overflow={ lost() })
    private val connectivity=context.getSystemService(ConnectivityManager::class.java)
    private val network=object:ConnectivityManager.NetworkCallback() { override fun onAvailable(network: Network) { scope.launch { if(!link.connected) retryAt=0L } } }
    init {
        host.onOrdinarySourceSelection=adapter::localSelection
        host.onOrdinaryDiscontinuity=adapter::discontinuity
        runCatching { connectivity.registerDefaultNetworkCallback(network) }
        scope.launch {
            for(envelope in link.events) {
                if(!link.current(envelope)) continue
                when(val event=envelope.event) {
                RemoteLink.Event.Open -> {
                    connecting=false; link.opened()
                    link.send(ClientFrame.Hello(HelloPayload(1u,run,listOf(LinkRole.Controller,LinkRole.Output),"android",Caps(true,false),adapter.state)))
                }
                RemoteLink.Event.Lost -> lost()
                is RemoteLink.Event.Frame -> onFrame(event.frame,event.receivedUs)
            }
        }
        }
        scope.launch {
            while(isActive) {
                val device=auth.authenticatedDeviceIdentity()
                val next=device?.let { Triple(it.serverUrl,it.accountId,it.loginGeneration) }
                if(identity!=next) {
                    link.close(); welcomed=false; connecting=false; adapter.identityChanged(); roster.replace(null); _you.value=null; controller=null; _selected.value=null; intents.clear(); identity=next; retryAt=0L
                }
                val now=now()
                if(link.terminated) lost()
                val foreground=PlaybackServiceConnection.isForeground
                val active=device!=null && (visible || foreground || intents.followed!=null)
                if(active) lastActive=now
                val retained=device!=null && (active || now-lastActive<30_000)
                if(retained && !connecting && !link.connected && now>=retryAt) {
                    credentials.accessToken?.let { connecting=true; retryAt=now+1000; link.connect(device!!.serverUrl,it) }
                } else if(!retained && (link.connected || connecting)) { if(welcomed) link.send(ClientFrame.Bye); link.close(); lost() }
                adapter.availability(device!=null && visible,!visible)
                if(welcomed && now-lastPing>=if(visible) 5000L else 15_000L) { lastPing=now; link.send(ClientFrame.Ping(PingPayload(nowUs().toULong()))) }
                intents.tick(roster.roster.value)
                adapter.tick()
                delay(10) // Main-looper work: a frozen application cannot renew presence.
            }
        }
        scope.launch { while(isActive) { adapter.sample(roster.roster.value); delay(if(adapter.shared) 10 else 250) } }
    }
    /** The single main-loop entry for already-decoded pushed server facts. */
    internal fun onFrame(frame: ServerFrame,receivedUs: Long) {
        when(frame) {
            is ServerFrame.Welcome -> {
                adapter.reset(); welcomed=true; controller=frame.value.you; _you.value=frame.value.you; boot=frame.value.boot_id; clock.reset(boot); roster.replace(null); intents.reconnect()
                if(_selected.value==null) _selected.value=preferences.getString("selected:${frame.value.you.account_id.value}",null)?.let { runCatching { RemoteWire.json.decodeFromString<DeviceKey>(it) }.getOrNull() } ?: frame.value.you
                lastPing=now(); link.send(ClientFrame.Ping(PingPayload(nowUs().toULong())))
            }
            is ServerFrame.Roster -> {
                roster.replace(frame.value)
                intents.tick(frame.value)
            }
            is ServerFrame.Command -> adapter.command(frame.value)
            is ServerFrame.Pong -> frame.value.let { clock.observe(boot,it.c0.toLong(),it.s1.toLong(),it.s2.toLong(),receivedUs) }
            is ServerFrame.IntentStatus -> intents.status(frame.value.id,frame.value.status)
            is ServerFrame.Error -> lost()
        }
        reconcileFollow()
    }
    private fun reconcileFollow() {
        if(intents.followed!=null) return
        val current=intents.view.value ?: return
        val play=current.intent as? Intent.Play ?: return
        if(current.status!=Status.Done) return
        val you=_you.value ?: return
        val device=roster.roster.value?.devices?.firstOrNull { it.key==play.value.to } ?: return
        val session=device.state.session ?: return
        // Associate the current Play with its factual execution receipt, including
        // Status-before-Roster and Roster-before-Status delivery. Never pick an
        // unrelated pre-existing session merely because the target was selected.
        if(session.item==play.value.item && session.role==Role.Leader &&
            device.state.last_intents.any { it.intent==IntentKey(you,current.id) && it.outcome==IntentOutcome.Done }) {
            intents.followed=session.id
        }
    }
    private fun lost() { welcomed=false; connecting=false; link.close(); adapter.cancelUnpromoted(); roster.replace(null); retryAt=now()+250 }
    fun select(device: DeviceKey) {
        _selected.value=device
        preferences.edit().putString("selected:${device.account_id.value}",RemoteWire.json.encodeToString(device)).apply()

    }
    fun follow(session: Id) { intents.followed=session }
    fun play(item: Item,from: From=From.Start): Boolean {
        val target=_selected.value ?: _you.value ?: return false
        return intents.submit(Intent.Play(PlayIntent(target,item,from,Mode.Now,false)))!=null
    }
    fun move(session: Id,to: DeviceKey): Boolean {
        val submitted=intents.submit(Intent.Move(MoveIntent(session,to,false)))!=null
        return submitted
    }
    fun positionUs(session: Session): Long? = clock.server(nowUs())?.let { session.timeline.positionAt(it) }
    fun seekBy(session: Session,deltaUs: Long) {
        val server=clock.server(nowUs()) ?: return
        control(session.id,Action.Seek(Seek(session.item.id,(session.timeline.positionAt(server)+deltaUs).coerceAtLeast(0).toULong())))
    }
    fun control(session: Id,action: Action) { intents.submit(Intent.Control(Control(session,action))) }
    override fun close() { host.onOrdinarySourceSelection={}; host.onOrdinaryDiscontinuity={}; link.close(); adapter.cancelUnpromoted(); runCatching { connectivity.unregisterNetworkCallback(network) }; scope.cancel() }
}
