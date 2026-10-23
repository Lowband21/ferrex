package com.ferrex.android.core.remote

import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlin.math.abs
import java.util.UUID

/** The host is the sole playback owner. This adapter contains no Media3 API or alternate runtime. */
internal class RemoteAdapter(private val host: PlaybackSessionHost,private val scope: CoroutineScope,
    private val clock: RemoteClock,private val boot: () -> Id,private val nowUs: () -> Long,
    private val route: suspend (Item) -> PlaybackRouteContract?,private val output: (DeviceState) -> Unit,
    private val result: (CommandPayload,CommandResult) -> Unit, private val initial: DeviceState,
    private val sampleFacts: suspend () -> OrdinaryPlaybackFacts? = { host.sampleOrdinaryPlayback() },
    private val overflow: () -> Unit = {}) {
    private sealed interface FollowAction {
        data class Seek(val appliedUs: Long,val target: Timeline,val paused: Boolean): FollowAction
        data class Start(val appliedUs: Long,val positionUs: Long): FollowAction
    }
    /** Transient measurements belong to ordinary native work, not command deadlines. */
    private class FollowTiming(var seekUs: Long=0,var startUs: Long=0)
    private class FollowExecution(val timing: FollowTiming=FollowTiming(),var action: FollowAction?=null)
    private var followTiming=FollowTiming()
    private data class Pending(val command: CommandPayload,var applied: Long,var alignment: NativeAlignment=NativeAlignment(),
        var scheduled: Timeline?=null,var prepared: Boolean=false,val execution: FollowExecution=FollowExecution())
    var state=initial
        private set
    private var template: Session?=null
    private var pending: Pending?=null
    private var load: Job?=null
    private var launched: Long?=null
    private var receipts=ArrayDeque<Pair<CommandPayload,CommandResult>>()
    private val queue=ArrayDeque<CommandPayload>()
    private val arrivals=linkedMapOf<Id,Pair<Long,Boolean>>()
    private val loading=mutableSetOf<Id>()
    private var lastSample: Long?=null
    private var discontinuityAt: Long?=null
    fun discontinuity() { discontinuityAt=nowUs() }
    private var lastPublished=initial
    var shared=false
        private set
    fun remember(receipt: Remembered) { state=state.copy(last_intents=(state.last_intents.filterNot { it.intent==receipt.intent }+receipt).takeLast(64)); publish() }
    fun availability(accepting: Boolean,background: Boolean) { val next=state.copy(accepts_remote_start=accepting,background=background); if(next!=state) { state=next; publish() } }
    private fun publish() { lastPublished=state; output(state) }
    private fun stop() { followTiming=FollowTiming(); load?.cancel(); load=null; pending=null; launched=null; template=null; host.finish(priorityStop=true); state=state.copy(session=null); publish() }
    fun cancelUnpromoted() {
        queue.clear(); receipts.clear()
        if(template?.role==Role.Follower || load?.isActive==true || pending?.command?.body is CommandBody.Load) stop() else pending=null
    }
    fun localSelection() {
        if(template?.role==Role.Follower || load?.isActive==true || pending?.command?.body is CommandBody.Load) stop()
        else { load?.cancel(); pending=null; queue.clear() }
    }
    fun identityChanged() { cancelUnpromoted(); host.finish(authorized=false,priorityStop=true); template=null; launched=null; pending=null; state=initial; publish() }
    fun reset() { cancelUnpromoted(); receipts.clear() }
    private fun complete(command: CommandPayload,value: CommandResult) {
        if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","result command=${command.id.value} ok=${value==CommandResult.Ok} local_us=${nowUs()}")
        val body=command.body
        val final=body !is CommandBody.Follow && body !is CommandBody.Discard && body !is CommandBody.Release && !(body is CommandBody.Load && body.value.start==Start.Prepare) &&
            (body !is CommandBody.Adopt || state.session?.let { it.id==body.value.session && it.item==body.value.item && it.owner_rev==body.value.owner_rev && it.role==Role.Leader && it.rendering in setOf(Rendering.Playing,Rendering.Paused) }==true)
        command.intent?.takeIf { final && state.last_intents.none { old -> old.intent==it } }?.let {
            val outcome=if(value==CommandResult.Ok) IntentOutcome.Done else IntentOutcome.Failed(Failed(FailedReason.LoadFailed((value as CommandResult.Err).value)))
            state=state.copy(last_intents=(state.last_intents+Remembered(it,outcome)).takeLast(64))
        }
        publish(); result(command,value)
        if(receipts.size==64) receipts.removeFirst()
        if(body !is CommandBody.Release && body !is CommandBody.Discard && body !is CommandBody.Adopt) receipts.addLast(command to value)
    }
    private fun reject(command: CommandPayload,message: String) = complete(command,CommandResult.Err(Detail(message.take(256))))
    private fun expired(command: CommandPayload): Boolean {
        if(command.body is CommandBody.Release || command.body is CommandBody.Discard) return false
        val arrival=arrivals[command.id] ?: (nowUs() to (command.body is CommandBody.Control || command.body is CommandBody.Volume))
        val elapsed=nowUs()-arrival.first
        val bound=if(arrival.second) 5_000_000L else if(command.id in loading) 45_000_000L else 20_000_000L
        return elapsed>=bound
    }
    fun command(command: CommandPayload) {
        if(command.id !in arrivals) { if(arrivals.size>=256) { val oldest=arrivals.keys.first { id -> id!=pending?.command?.id && queue.none { it.id==id } };arrivals.remove(oldest);loading.remove(oldest) }; arrivals[command.id]=nowUs() to (command.body is CommandBody.Control || command.body is CommandBody.Volume) }
        if(expired(command) && command.body !is CommandBody.Adopt) { reject(command,"Playback request timed out."); return }
        receipts.firstOrNull { it.first.id==command.id && (command.body !is CommandBody.Follow || it.first==command) }?.let { publish(); result(command,it.second); return }
        if(pending?.command?.let { it.id==command.id && (command.body !is CommandBody.Follow || it==command) }==true || queue.contains(command)) return
        val immediate=command.body is CommandBody.Discard || command.body is CommandBody.Release || command.body is CommandBody.Adopt || command.body is CommandBody.Follow
        if(pending!=null && !immediate) {
            if(queue.size<64) queue.addLast(command)
            else { cancelUnpromoted(); overflow() }
            return
        }
        when(val body=command.body) {
            is CommandBody.Load -> {
                val value=body.value
                if(template?.let { it.id==value.session && it.role==Role.Leader && (it.owner_rev.value>value.owner_rev.value || (value.start==Start.Prepare && it.owner_rev.value>=value.owner_rev.value)) }==true) { reject(command,"Playback changed"); return }
                stop()
                template=Session(value.session,value.owner_rev,value.item,Rendering.Loading,Timeline(boot(),nowUs().toULong(),0u,0),value.role,value.queue)
                pending=Pending(command,nowUs())
                load=scope.launch {
                    val resolved=route(value.item)
                    ensureActive()
                    if(pending?.command!=command) return@launch
                    if(resolved==null) { pending=null; reject(command,"This item is not available to play."); return@launch }
                    val position=when(val from=value.from) { From.Start -> 0.0; is From.At -> from.value.us.toDouble()/1_000_000 }
                    if(!host.launch(resolved.copy(startPositionSeconds=position,startOver=false),startPaused=value.start!=Start.Playing,origin=PlaybackInputOrigin.Receiver)) { pending=null; reject(command,"Playback could not start."); return@launch }
                    launched=host.launchId
                    state=state.copy(session=template); publish()
                }
            }
            is CommandBody.Discard -> { val value=body.value; if(template?.let { it.id==value.session && it.item==value.item && it.role==Role.Follower }==true) stop(); complete(command,CommandResult.Ok) }
            is CommandBody.Release -> { val value=body.value; if(template?.let { it.id==value.session && it.owner_rev.value<value.below_rev.value }==true) stop(); complete(command,CommandResult.Ok) }
            is CommandBody.Adopt -> {
                val value=body.value
                if(state.session?.let { it.id==value.session && it.item==value.item }!=true ||
                    (pending?.command?.body is CommandBody.Load && state.session?.rendering !in setOf(Rendering.Playing,Rendering.Paused)) ||
                    template?.let { it.id==value.session && it.item==value.item && it.owner_rev.value<=value.owner_rev.value }!=true) { reject(command,"Playback changed"); return }
                template=template?.copy(owner_rev=value.owner_rev,role=Role.Leader)
                pending=Pending(command,nowUs())
            }
            is CommandBody.Follow -> { val value=body.value
                if(template?.let { it.id==value.session && it.item==value.item && it.role==Role.Follower }!=true) { reject(command,"Playback changed"); return }
                // Fresh source timelines track an already-playing ordinary
                // follower without repeating its initial paused seek/start.
                // Alignment remains fresh for this exact Follow command.
                val previous=pending?.takeIf { old -> (old.command.body as? CommandBody.Follow)?.value?.let {
                    it.session==value.session && it.item==value.item && it.timeline.clock_id==value.timeline.clock_id
                }==true && old.prepared }
                val tracking=previous!=null || (value.timeline.rate_ppm!=0 && state.session?.let {
                    it.id==value.session && it.item==value.item && it.role==Role.Follower && it.rendering==Rendering.Playing
                }==true)
                pending=Pending(command,previous?.applied ?: nowUs(),scheduled=previous?.scheduled,prepared=tracking,execution=previous?.execution ?: FollowExecution(followTiming))
            }
            is CommandBody.Control -> {
                val value=body.value
                if(template?.id!=value.session) { reject(command,"Playback changed"); return }
                if(value.action is Action.Next) {
                    val current=template!!
                    val next=current.queue.firstOrNull()
                    if(current.item.id!=value.action.value.from_item || next==null) { reject(command,"There is no next item."); return }
                    val load=Load(current.id,current.owner_rev,next,From.Start,Start.Playing,current.queue.drop(1),current.role)
                    command(command.copy(body=CommandBody.Load(load)))
                    return
                }
                val applied=when(val action=value.action) {
                    Action.Play -> host.dispatchControl(PlaybackControl.SetPlaying(true),origin=PlaybackInputOrigin.Receiver)
                    Action.Pause -> host.dispatchControl(PlaybackControl.SetPlaying(false),origin=PlaybackInputOrigin.Receiver)
                    is Action.Seek -> template?.item?.id==action.value.item && host.dispatchControl(PlaybackControl.Seek((action.value.us/1000u).toLong()),origin=PlaybackInputOrigin.Receiver)
                    is Action.Next -> false
                }
                if(applied) pending=Pending(command,nowUs()) else reject(command,"Playback control could not be applied.")
            }
            is CommandBody.Volume -> { if(host.dispatchControl(PlaybackControl.Volume(body.value.ppm.toFloat()/1_000_000),origin=PlaybackInputOrigin.Receiver)) pending=Pending(command,nowUs()) else reject(command,"Volume could not be applied.") }
            is CommandBody.QueueNext -> { template=template?.copy(queue=(template!!.queue+body.value.item).take(64)); complete(command,CommandResult.Ok) }
        }
    }
    /** Main-loop deadlines remain live while a native queue observation is suspended. */
    fun tick() {
        pending?.takeIf { expired(it.command) }?.let { old ->
            if(old.command.body is CommandBody.Load) stop() else pending=null
            reject(old.command,"Playback request timed out.")
        }
        if(pending==null && queue.isNotEmpty()) command(queue.removeFirst())
    }
    suspend fun sample(roster: RosterPayload?) {
        tick()
        val native=sampleFacts()
        val active=host.activeRoute
        if(active!=null && launched!=host.launchId) {
            load?.cancel(); pending=null; queue.clear(); launched=host.launchId
            template=Session(Id(UUID.randomUUID().toString()),OwnerRev(1u),Item(Id(active.logicalMediaId),Kind.Video),Rendering.Loading,Timeline(boot(),nowUs().toULong(),0u,0))
        }
        val template=template
        if(native!=null && template!=null && native.logicalId==template.item.id.value && native.sampledUs!=lastSample) {
            lastSample=native.sampledUs
            val server=clock.server(native.sampledUs) ?: return
            val rendering=when { native.loading -> Rendering.Loading; native.playing && native.rendered -> Rendering.Playing; native.paused && native.rendered -> Rendering.Paused; else -> Rendering.Buffering }
            val rate=if(rendering==Rendering.Playing) (native.rate*1_000_000).toInt() else 0
            val position=native.positionUs ?: template.timeline.position_us.toLong()
            val outputs=roster?.devices.orEmpty().mapNotNull { d -> d.state.session?.takeIf { it.id==template.id }?.let { Output(d.key,it.role) } }.take(2)
            val timeline=if(rendering==Rendering.Loading && lastPublished.session?.let { it.id==template.id && it.item==template.item && it.rendering==Rendering.Loading }==true)
                lastPublished.session!!.timeline else Timeline(boot(),server.toULong(),position.toULong(),rate)
            val actual=template.copy(rendering=rendering,timeline=timeline,outputs=outputs)
            this.template=actual
            shared=(actual.role==Role.Follower || outputs.size>1) && rendering!=Rendering.Loading
            if(shared && com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","native session=${actual.id.value} role=${actual.role} server_us=$server position_us=$position requested_us=${native.requestedUs} sampled_us=${native.sampledUs} uncertainty_us=${native.uncertaintyUs} rendering=$rendering rate_ppm=$rate position_present=${native.positionUs!=null}")
            state=state.copy(session=actual,volume_ppm=(native.volume*1_000_000).toUInt())
            val changed=discontinuityAt?.let { native.requestedUs>=it }==true
            if(changed) discontinuityAt=null
            if(changed || (rendering==Rendering.Loading && pending!=null) || publicationChanged(lastPublished,state,server,shared)) publish()
            val p=pending
            if(rendering==Rendering.Loading && p!=null) loading.add(p.command.id)
            if(p!=null && native.requestedUs>p.applied) {
                val done=when(val body=p.command.body) {
                    is CommandBody.Load -> if(body.value.start==Start.Playing) rendering==Rendering.Playing else rendering==Rendering.Paused
                    is CommandBody.Adopt -> actual.role==Role.Leader && rendering in setOf(Rendering.Playing,Rendering.Paused)
                    is CommandBody.Control -> when(val action=body.value.action) { Action.Play -> rendering==Rendering.Playing; Action.Pause -> rendering==Rendering.Paused; is Action.Seek -> abs(position-action.value.us.toLong())<250_000; is Action.Next -> false }
                    is CommandBody.Follow -> follow(p,body.value.timeline,actual,native)
                    is CommandBody.Volume -> abs(native.volume-body.value.ppm.toFloat()/1_000_000)<0.001f
                    else -> false
                }
                if(done) { pending=null; complete(p.command,CommandResult.Ok) }
                else if(native.failure!=null) { pending=null; reject(p.command,native.failure) }
            }
        } else if(active==null && load?.isActive!=true) { this.template=null; launched=null; if(state.session!=null) { state=state.copy(session=null); publish() } }
        val failure=(host.state.value as? PlaybackPlayerState.Error)?.failure?.message
        if(failure!=null) pending?.let { pending=null; reject(it.command,failure) }
        tick()
    }
    private fun follow(p: Pending,leader: Timeline,actual: Session,native: OrdinaryPlaybackFacts): Boolean {
        // Actual READY plus a position is required before interpreting drift.
        if(native.positionUs==null || actual.rendering !in setOf(Rendering.Playing,Rendering.Paused)) return false
        fun applied(action: String) {
            p.applied=nowUs();p.alignment=NativeAlignment()
            if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","follow_apply command=${p.command.id.value} action=$action applied_us=${p.applied} schedule_anchor_us=${p.scheduled?.anchor_us} schedule_position_us=${p.scheduled?.position_us}")
        }
        fun seekFuture(pause: Boolean): Boolean {
            val lead=p.execution.timing.seekUs+if(native.paused) p.execution.timing.startUs else 0
            val schedule=clock.future(leader,nowUs().let { if(it>Long.MAX_VALUE-lead) Long.MAX_VALUE else it+lead }) ?: return false
            p.scheduled=schedule
            if(pause) host.dispatchControl(PlaybackControl.SetPlaying(false),origin=PlaybackInputOrigin.Receiver)
            if(!host.dispatchControl(PlaybackControl.Seek(schedule.position_us.toLong()/1000),origin=PlaybackInputOrigin.Receiver)) return false
            p.prepared=true;applied(if(pause) "PauseSeek" else "FutureSeek")
            p.execution.action=FollowAction.Seek(p.applied,schedule,native.paused || pause)
            return true
        }
        if(!p.prepared) { seekFuture(true);return false }
        when(val action=p.execution.action) {
            is FollowAction.Seek -> {
                // A stale READY position cannot settle a later native seek.
                if(action.paused && abs(native.positionUs-action.target.position_us.toLong())>=15_000) return false
                p.execution.timing.seekUs=(native.sampledUs-action.appliedUs).coerceAtLeast(0)
                p.execution.action=null
                val server=clock.server(nowUs()) ?: return false
                if(leader.rate_ppm!=0 && native.paused && server>action.target.anchor_us.toLong()+15_000) {
                    seekFuture(false);return false
                }
            }
            is FollowAction.Start -> {
                // PlayWhenReady/READY can precede decoder progress by a variable
                // interval. Measure the matching actual start before correction.
                if(!native.playing || native.positionUs<=action.positionUs) return false
                p.execution.timing.startUs=(native.sampledUs-action.appliedUs).coerceAtLeast(0)
                p.execution.action=null
            }
            null -> Unit
        }
        val schedule=p.scheduled
        if(schedule!=null && (clock.server(nowUs()) ?: return false)<schedule.anchor_us.toLong()-p.execution.timing.startUs) return false
        val paused=leader.rate_ppm==0
        if(native.paused!=paused) {
            if(host.dispatchControl(PlaybackControl.SetPlaying(!paused),origin=PlaybackInputOrigin.Receiver)) {
                applied("Playing")
                if(!paused) p.execution.action=FollowAction.Start(p.applied,native.positionUs)
            }
            return false
        }
        val error=leader.positionAt(actual.timeline.anchor_us.toLong())-native.positionUs
        val distance=abs(error)
        if(distance>300_000 || (paused && distance>=15_000)) {
            // Hard correction keeps the existing300ms policy, but targets
            // a future position using this output's latest seek measurement.
            seekFuture(false)
            return false
        }
        if(!paused) {
            val rate=correctionRatePpm(error,leader.rate_ppm)/1_000_000f
            if(abs(rate-native.rate)>0.000001f) {
                if(host.setOrdinaryRate(rate)) applied("Rate")
                return false
            }
        }
        val uncertainty=clock.uncertainty().let { if(it>Long.MAX_VALUE-native.uncertaintyUs) Long.MAX_VALUE else it+native.uncertaintyUs }
        if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","follow_observe command=${p.command.id.value} applied_us=${p.applied} requested_us=${native.requestedUs} sampled_us=${native.sampledUs} error_us=$error rate_ppm=${actual.timeline.rate_ppm} uncertainty_us=$uncertainty")
        return p.alignment.observe(leader,if(paused) Rendering.Paused else Rendering.Playing,actual,uncertainty)
    }
}
