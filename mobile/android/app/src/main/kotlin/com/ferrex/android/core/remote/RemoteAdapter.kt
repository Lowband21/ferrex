package com.ferrex.android.core.remote

import com.ferrex.android.core.playback.*
import kotlinx.coroutines.*
import kotlin.math.abs
import java.util.UUID

/** The host is the sole playback owner. This adapter contains no Media3 API or alternate runtime. */
internal class RemoteAdapter(private val host: PlaybackSessionHost,private val scope: CoroutineScope,
    private val clock: RemoteClock,private val boot: () -> Id,private val nowUs: () -> Long,
    private val admit: suspend (Item) -> PlaybackAdmission<BoundPlaybackTarget>,private val output: (DeviceState) -> Unit,
    private val result: (CommandPayload,CommandResult) -> Unit, private val initial: DeviceState,
    private val sampleFacts: suspend () -> OrdinaryPlaybackFacts? = { host.sampleOrdinaryPlayback() },
    private val overflow: () -> Unit = {},
    /** How uncertain the current audio route's own latency reporting is (e.g. Bluetooth). */
    private val outputUncertaintyUs: () -> Long = { 0 }) {
    /** Follow only: muted acquisition against the leader's timeline. */
    private data class Pending(val command: CommandPayload,var applied: Long,var acquisition: Acquisition?=null)
    /** Native latency learned on this output across moves. Seeded from a current phone,
     *  where a Media3 start lands 446-478 ms after the request; measurement replaces it. */
    private val lead=Lead(460_000,460_000)
    private var fadeStart: Long?=null
    /** A finished acquisition stays with its follower so a re-sent Follow does not re-acquire. */
    private var aligned: Pair<Follow,Acquisition>?=null
    val following get() = pending?.command?.body is CommandBody.Follow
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
    private fun restoreOutput() { fadeStart=null; host.setOutputGain(1f) }
    private fun stop() { restoreOutput(); aligned=null; load?.cancel(); load=null; pending=null; launched=null; template=null; host.finish(priorityStop=true); state=state.copy(session=null); publish() }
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
    private fun refuseLoad(command: CommandPayload, stage: String, failure: PlaybackAdmissionFailure) {
        playbackAdmissionRefused(stage, failure.code)
        pending=null
        reject(command, failure.message)
    }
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
                    val resolved=admit(value.item)
                    ensureActive()
                    if(pending?.command!=command) return@launch
                    if(resolved is PlaybackAdmission.Refused) { refuseLoad(command,"remote_target",resolved.failure); return@launch }
                    val target=(resolved as PlaybackAdmission.Ready).value
                    val position=when(val from=value.from) { From.Start -> 0.0; is From.At -> from.value.us.toDouble()/1_000_000 }
                    val launch=host.launchReceived(target,position,startPaused=value.start!=Start.Playing)
                    if(launch is PlaybackAdmission.Refused) { refuseLoad(command,"remote_launch",launch.failure); return@launch }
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
                // A refresh of the same leader keeps acquisition progress; an
                // equivalent timeline keeps a finished acquisition finished.
                val now=clock.server(nowUs())
                val previous=(pending?.takeIf { old -> (old.command.body as? CommandBody.Follow)?.value?.let {
                    it.session==value.session && it.item==value.item }==true }?.acquisition
                    ?: aligned?.takeIf { it.first.session==value.session && it.first.item==value.item }?.second)
                    ?.takeIf { now!=null && it.leader.clock==value.timeline.clock_id }
                if(now!=null) previous?.retarget(LeaderTimeline.of(value.timeline),now)
                if(previous?.isDone==true) { pending=null; complete(command,CommandResult.Ok); return }
                pending=Pending(command,nowUs(),previous)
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
        fadeStart?.let { start ->
            val gain=((nowUs()-start).toFloat()/FollowPolicy.FADE_US).coerceAtMost(1f)
            host.setOutputGain(gain)
            if(gain>=1f) fadeStart=null
        }
        // Acquisition timers (bursts, draining, fade) advance without samples too.
        pending?.let { p -> p.acquisition?.let { acquisition -> clock.server(nowUs())?.let { now ->
            if(apply(acquisition.step(now,null,lead))) { finishFollow(p,acquisition) }
        } } }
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
            val actual=template.copy(rendering=rendering,timeline=timeline,outputs=outputs,duration_us=native.durationUs?.toULong() ?: template.duration_us)
            this.template=actual
            shared=(actual.role==Role.Follower || outputs.size>1) && rendering!=Rendering.Loading
            if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","native session=${actual.id.value} role=${actual.role} server_us=$server position_us=$position requested_us=${native.requestedUs} sampled_us=${native.sampledUs} uncertainty_us=${native.uncertaintyUs} rendering=$rendering rate_ppm=$rate position_present=${native.positionUs!=null}")
            state=state.copy(session=actual,volume_ppm=(native.volume*1_000_000).toUInt())
            val changed=discontinuityAt?.let { native.requestedUs>=it }==true
            if(changed) discontinuityAt=null
            // A shared leader republishes small drift for its followers; a follower
            // publishes its measured timeline when acquisition completes.
            if(changed || (rendering==Rendering.Loading && pending!=null) || publicationChanged(lastPublished,state,server,shared && actual.role==Role.Leader)) publish()
            val p=pending
            if(rendering==Rendering.Loading && p!=null) loading.add(p.command.id)
            if(p!=null && native.requestedUs>p.applied) {
                val done=when(val body=p.command.body) {
                    is CommandBody.Load -> if(body.value.start==Start.Playing) rendering==Rendering.Playing else rendering==Rendering.Paused
                    is CommandBody.Adopt -> actual.role==Role.Leader && rendering in setOf(Rendering.Playing,Rendering.Paused)
                    is CommandBody.Control -> when(val action=body.value.action) { Action.Play -> rendering==Rendering.Playing; Action.Pause -> rendering==Rendering.Paused; is Action.Seek -> abs(position-action.value.us.toLong())<250_000; is Action.Next -> false }
                    is CommandBody.Follow -> follow(p,body.value.timeline,rendering,native,server)
                    is CommandBody.Volume -> abs(native.volume-body.value.ppm.toFloat()/1_000_000)<0.001f
                    else -> false
                }
                if(done) { p.acquisition?.let { finishFollow(p,it) } ?: run { pending=null; complete(p.command,CommandResult.Ok) } }
                else if(native.failure!=null) { pending=null; reject(p.command,native.failure) }
            }
        } else if(active==null && load?.isActive!=true) { this.template=null; launched=null; if(state.session!=null) { state=state.copy(session=null); publish() } }
        val failure=(host.state.value as? PlaybackPlayerState.Error)?.failure?.message
        if(failure!=null) pending?.let { pending=null; reject(it.command,failure) }
        tick()
    }
    private fun follow(p: Pending,leader: Timeline,rendering: Rendering,native: OrdinaryPlaybackFacts,server: Long): Boolean {
        val now=clock.server(nowUs()) ?: return false
        val acquisition=p.acquisition ?: Acquisition(LeaderTimeline.of(leader),now).also { p.acquisition=it }
        val sample=native.positionUs?.let { position ->
            val uncertainty=listOf(clock.uncertainty(),native.uncertaintyUs,outputUncertaintyUs())
                .fold(0L) { sum,it -> if(it>Long.MAX_VALUE-sum) Long.MAX_VALUE else sum+it }
            FollowSample(clock.server(native.requestedUs) ?: 0,server,position,rendering,
                kotlin.math.round(native.rate*1_000_000).toInt(),uncertainty)
        }
        return apply(acquisition.step(now,sample,lead))
    }
    private fun finishFollow(p: Pending,acquisition: Acquisition) {
        (p.command.body as? CommandBody.Follow)?.let { follow ->
            aligned=follow.value to acquisition
            val measured=clock.server(nowUs())?.let(acquisition::measuredTimeline)
            val session=state.session?.takeIf { it.id==follow.value.session }
            if(measured!=null && session!=null) { state=state.copy(session=session.copy(timeline=measured)); publish() }
        }
        pending=null; complete(p.command,CommandResult.Ok)
    }
    /** Executes acquisition actions through the host's ordinary entry points; true when done. */
    private fun apply(acts: List<FollowAct>): Boolean {
        var done=false
        for(act in acts) {
            if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","follow_act act=$act lead=$lead local_us=${nowUs()}")
            when(act) {
                FollowAct.Mute -> { fadeStart=null; host.setOutputGain(0f) }
                FollowAct.Unmute -> fadeStart=nowUs()
                is FollowAct.Seek -> host.dispatchControl(PlaybackControl.Seek(act.positionUs/1000),origin=PlaybackInputOrigin.Receiver)
                FollowAct.Play -> host.dispatchControl(PlaybackControl.SetPlaying(true),origin=PlaybackInputOrigin.Receiver)
                FollowAct.Pause -> host.dispatchControl(PlaybackControl.SetPlaying(false),origin=PlaybackInputOrigin.Receiver)
                is FollowAct.Rate -> host.setOrdinaryRate(act.ppm/1_000_000f)
                is FollowAct.Done -> done=true
            }
        }
        return done
    }
}
