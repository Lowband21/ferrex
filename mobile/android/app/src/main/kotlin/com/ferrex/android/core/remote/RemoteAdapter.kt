package com.ferrex.android.core.remote

import com.ferrex.android.core.playback.*
import com.ferrex.android.core.api.ApiResult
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
    private val outputUncertaintyUs: () -> Long = { 0 },
    private val channels: ChannelRemotePlaybackPort? = null) {
    /** Follow only: muted acquisition against the leader's timeline. */
    private data class Pending(val command: CommandPayload,var applied: Long,var acquisition: Acquisition?=null,var channelSettled: Boolean=false,
        val seek: SeekFence?=null)
    private data class SeekFence(val session: Id,val owner: OwnerRev,val item: Item,val launch: Long,val generation: Long,val input: Long)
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
    private data class SourceExit(val command: CommandPayload,val launch: Long,val native: Long,val input: Long)
    private var sourceExit: SourceExit?=null
    private fun phase(command: CommandPayload,label: String)=command.intent?.let {command.id==assignedCommandId(boot(),it,label)}==true
    private fun restoreCurrent(command: CommandPayload,value: LoadChannel): Boolean {
        val exit=sourceExit ?: return false
        val previous=(exit.command.body as? CommandBody.ExitChannel)?.value ?: return false
        return command.intent!=null && command.intent==exit.command.intent && value.session==previous.session && value.channel==previous.channel &&
            host.launchId==exit.launch && host.nativeGeneration==exit.native && host.localMutationSequence==exit.input && host.activeRoute==null
    }
    private fun channelCancellationMatches(load: CommandPayload,exit: CommandPayload): Boolean {
        val value=(load.body as? CommandBody.LoadChannel)?.value ?: return false
        val target=(exit.body as? CommandBody.ExitChannel)?.value ?: return false
        return value.session==target.session && value.channel.channel_id==target.channel.channel_id && load.intent==exit.intent
    }
    /** Retire only this phase's pending/queued acquisition; newer intents retain their place. */
    private fun cancelChannelLoads(exit: CommandPayload): Pair<Boolean,Boolean> {
        val active=pending?.command?.takeIf {channelCancellationMatches(it,exit)}
        val cancelled=listOfNotNull(active)+queue.filter {channelCancellationMatches(it,exit)}
        if(cancelled.isEmpty())return false to false
        if(active!=null) {load?.cancel();load=null;pending=null}
        queue.removeAll {channelCancellationMatches(it,exit)}
        cancelled.forEach {reject(it,"Playback was closed on this device.");channels?.cancelRemoteCommand(it.id.value)}
        return (active!=null) to true
    }
    private var receipts=ArrayDeque<Pair<CommandPayload,CommandResult>>()
    private val queue=ArrayDeque<CommandPayload>()
    private val arrivals=linkedMapOf<Id,Pair<Long,Boolean>>()
    private val loading=mutableSetOf<Id>()
    private var lastSample: Long?=null
    private var discontinuityAt: Long?=null
    fun discontinuity() { discontinuityAt=nowUs() }
    /** Called synchronously by the host before its EOF continuation retires the old item. */
    fun nativePlaybackEnded(end: NativePlaybackEnd) {
        val p=pending ?: return
        val fence=p.seek ?: return
        val control=(p.command.body as? CommandBody.Control)?.value ?: return
        val seek=(control.action as? Action.Seek)?.value ?: return
        val owner=template ?: return
        if(control.session!=fence.session || seek.item!=fence.item.id || owner.id!=fence.session || owner.owner_rev!=fence.owner || owner.item!=fence.item ||
            end.launch!=fence.launch || host.launchId!=fence.launch || end.generation!=fence.generation || host.nativeGeneration!=fence.generation ||
            host.localMutationSequence!=fence.input || host.activeRoute!=end.route || end.route.logicalMediaId!=fence.item.id.value) return
        val duration=end.durationMs.takeIf {it>0}?.toULong()?.times(1000uL)
        val reachedTarget=abs(end.positionMs.coerceIn(0,Long.MAX_VALUE/1000)*1000-seek.us.coerceAtMost(Long.MAX_VALUE.toULong()).toLong())<250_000
        if((duration!=null && seek.us>=duration) || reachedTarget) {
            pending=null
            complete(p.command,CommandResult.Ok)
        }
    }

    /** A continuation consumes only the existing rendering owner, never a follower. */
    fun captureSeriesContinuation(expectedLaunch: Long, route: PlaybackRouteContract): RemoteSeriesContinuation? {
        val session=template?.takeIf {it.channel==null && it.role==Role.Leader && it.item.id.value==route.logicalMediaId} ?: return null
        val localInput=host.localMutationSequence
        fun sameOwner()=template?.let {it.id==session.id && it.owner_rev==session.owner_rev && it.item==session.item && it.role==Role.Leader}==true
        fun current()=sameOwner() && host.localMutationSequence==localInput && host.launchId==expectedLaunch && host.activeRoute==route
        if(!current())return null
        return RemoteSeriesContinuation(::current) { next ->
            if(sameOwner() && host.activeRoute==next && host.launchId!=expectedLaunch) {
                template=session.copy(item=Item(Id(next.logicalMediaId),session.item.kind),queue=emptyList(),rendering=Rendering.Loading,
                    timeline=Timeline(boot(),clock.server(nowUs())?.toULong() ?: 0u,(next.initialStartPositionMs*1000).toULong(),0),duration_us=null)
                launched=host.launchId;state=state.copy(session=template);publish();discontinuity()
            }
        }
    }
    fun publishQueue(route: PlaybackRouteContract, items: List<Item>) {
        val current=template?.takeIf {it.channel==null && it.role==Role.Leader && host.activeRoute==route && it.item.id.value==route.logicalMediaId} ?: return
        val queue=items.take(64)
        if(current.queue!=queue) {template=current.copy(queue=queue);state=state.copy(session=state.session?.takeIf {it.id==current.id}?.copy(queue=queue));publish()}
    }

    private var lastPublished=initial
    var shared=false
        private set
    fun remember(receipt: Remembered) { state=state.copy(last_intents=(state.last_intents.filterNot { it.intent==receipt.intent }+receipt).takeLast(64)); publish() }
    fun availability(accepting: Boolean,background: Boolean) { val next=state.copy(accepts_remote_start=accepting,background=background); if(next!=state) { state=next; publish() } }
    private fun publish() { lastPublished=state; output(state) }
    private fun restoreOutput() { fadeStart=null; host.setOutputGain(1f) }
    /** A cancelled native load is terminal on this process, including across link reconnects. */
    private fun cancelLoads() {
        val cancelled=listOfNotNull(pending?.command).plus(queue).filter { it.body is CommandBody.Load || it.body is CommandBody.LoadChannel || it.body is CommandBody.ExitChannel }.distinctBy { it.id }
        load?.cancel(); load=null; pending=null; queue.clear()
        cancelled.forEach {
            // Receipt first, then cancellation of the same retained channel operation.
            reject(it,"Playback was closed on this device.")
            if(it.body is CommandBody.LoadChannel || it.body is CommandBody.ExitChannel) channels?.cancelRemoteCommand(it.id.value)
        }
    }
    private fun stop() {
        // Retire adapter authority before touching a broken native output. Each
        // cleanup step can fail independently; none may leave an old follower
        // installed so that every subsequent Welcome repeats the same failure.
        sourceExit=null;fadeStart=null;aligned=null;launched=null;template=null
        state=state.copy(session=null)
        try { cancelLoads() } finally {
            try { restoreOutput() } finally {
                try { host.finish(priorityStop=true) } finally { publish() }
            }
        }
    }
    fun cancelUnpromoted() {
        if(template?.role==Role.Follower || load?.isActive==true || pending?.command?.body is CommandBody.Load || pending?.command?.body is CommandBody.LoadChannel) stop() else cancelLoads()
    }
    fun localSelection() {
        sourceExit=null
        if(template?.role==Role.Follower || load?.isActive==true || pending?.command?.body is CommandBody.Load || pending?.command?.body is CommandBody.LoadChannel) stop()
        else cancelLoads()
    }
    fun identityChanged() { sourceExit=null;cancelUnpromoted(); host.finish(authorized=false,priorityStop=true); template=null; launched=null; pending=null; state=initial; publish() }
    fun reset() { cancelUnpromoted() }
    private fun complete(command: CommandPayload,value: CommandResult) {
        if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","result command=${command.id.value} ok=${value==CommandResult.Ok} local_us=${nowUs()}")
        val body=command.body
        val final=body !is CommandBody.Follow && body !is CommandBody.Discard && body !is CommandBody.Release && body !is CommandBody.ExitChannel && (body !is CommandBody.LoadChannel || phase(command,"load-channel") && state.session?.let {it.id==body.value.session && it.owner_rev==body.value.owner_rev && it.channel==body.value.channel && it.role==Role.Leader && it.rendering in setOf(Rendering.Playing,Rendering.Paused)}==true) && !(body is CommandBody.Load && body.value.start==Start.Prepare) &&
            (body !is CommandBody.Adopt || state.session?.let { it.id==body.value.session && it.item==body.value.item && it.owner_rev==body.value.owner_rev && it.role==Role.Leader && it.rendering in setOf(Rendering.Playing,Rendering.Paused) }==true)
        command.intent?.takeIf { final && state.last_intents.none { old -> old.intent==it } }?.let {
            val outcome=if(value==CommandResult.Ok) IntentOutcome.Done else IntentOutcome.Failed(Failed(FailedReason.LoadFailed((value as CommandResult.Err).value)))
            state=state.copy(last_intents=(state.last_intents+Remembered(it,outcome)).takeLast(64))
        }
        publish(); result(command,value)
        receipts.removeAll { it.first.id==command.id }
        if(receipts.size==64) receipts.removeFirst()
        if(body !is CommandBody.Release && body !is CommandBody.Discard && body !is CommandBody.Adopt) receipts.addLast(command to value)
    }
    private fun reject(command: CommandPayload,message: String) = complete(command,CommandResult.Err(Detail(message.take(256))))
    private fun failPending(message: String) {
        val failed=pending ?: return
        val body=failed.command.body
        val installed=(body as? CommandBody.LoadChannel)?.value?.let { load ->
            template?.let { it.id==load.session && it.channel?.channel_id==load.channel.channel_id && launched==host.launchId }==true
        }==true
        pending=null;load?.cancel();load=null
        if(body is CommandBody.Follow) {
            aligned=null
            restoreOutput()
            host.setOrdinaryRate(body.value.timeline.rate_ppm.takeIf {it>0}?.div(1_000_000f) ?: 1f)
        }
        reject(failed.command,message)
        if(body is CommandBody.LoadChannel || body is CommandBody.ExitChannel) channels?.cancelRemoteCommand(failed.command.id.value)
        if(installed) {restoreOutput();aligned=null;launched=null;template=null;host.finish(priorityStop=true);state=state.copy(session=null);publish()}
    }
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
        receipts.firstOrNull { it.first.id==command.id && (command.body !is CommandBody.Follow || it.first==command) }?.let { publish(); result(command,it.second); return }
        if(expired(command) && command.body !is CommandBody.Adopt) { reject(command,"Playback request timed out."); return }
        if(pending?.command?.let { it.id==command.id && (command.body !is CommandBody.Follow || it==command) }==true || queue.contains(command)) return
        val immediate=(command.body is CommandBody.ExitChannel && (phase(command,"cancel-channel") || pending?.command?.let {channelCancellationMatches(it,command)}==true || queue.any {channelCancellationMatches(it,command)})) || (command.body is CommandBody.Control && pending?.command?.body is CommandBody.Follow) || command.body is CommandBody.Discard || command.body is CommandBody.Release || command.body is CommandBody.Adopt || command.body is CommandBody.Follow
        if(pending!=null && !immediate) {
            if(queue.size<64) queue.addLast(command)
            else { cancelUnpromoted(); overflow() }
            return
        }
        when(val body=command.body) {
            is CommandBody.ExitChannel -> {
                val originalPending=pending?.command?.takeIf {channelCancellationMatches(it,command)}
                val originalQueued=queue.firstOrNull {channelCancellationMatches(it,command)}
                val originalReceipt=receipts.lastOrNull {channelCancellationMatches(it.first,command)}?.first
                val source=sourceExit?.takeIf {it.command.intent==command.intent}
                val cleanup=originalPending!=null || queue.any {channelCancellationMatches(it,command)} || phase(command,"cancel-channel")
                val original=originalPending ?: originalQueued ?: originalReceipt
                val originalId=original?.id ?: command.intent?.let {assignedCommandId(boot(),it,if(source!=null) "restore-channel" else "load-channel")}
                val (cancelledPending,cancelledAny)=cancelChannelLoads(command)
                if(phase(command,"cancel-channel")) {
                    if(source!=null) sourceExit=null
                    if(original==null && originalId!=null) reject(command.copy(id=originalId),"Playback was closed on this device.")
                }
                // A queued phase was positively never dispatched. Its cached Err
                // retires that exact admission before acknowledging NoEffect.
                if(cancelledAny && !cancelledPending && originalPending==null && originalReceipt==null) {complete(command,CommandResult.Ok);return}
                if(cleanup && pending!=null) {
                    originalId?.let {channels?.cancelRemoteCommand(it.value)}
                    reject(command,"A newer playback request superseded this move.");return
                }
                val port=channels ?: return reject(command,"Channel playback is unavailable.")
                if(!cleanup && template?.let {it.id==body.value.session && it.channel?.channel_id==body.value.channel.channel_id}!=true) {reject(command,"Channel playback changed.");return}
                pending=Pending(command,nowUs())
                val input=host.localMutationSequence
                load=scope.launch {
                    if(cleanup) {
                        if(originalId==null) {failPending("The original channel action is unavailable.");return@launch}
                        val outcome=port.cancelAndExitChannel(body.value.channel.channel_id.value,originalId.value,command.id.value)
                        ensureActive();if(pending?.command!=command)return@launch
                        if(outcome is ApiResult.Success && outcome.data!=ChannelCancellationDisposition.Superseded) {
                            pending=null
                            if(template?.let {it.id==body.value.session && it.channel?.channel_id==body.value.channel.channel_id}==true && host.activeRoute==null) {
                                template=null;launched=null;state=state.copy(session=null)
                            }
                            complete(command,CommandResult.Ok)
                        } else failPending(if(outcome is ApiResult.Success) "A newer channel action superseded this move." else channelFailure(outcome))
                    } else {
                        val outcome=port.exitChannel(body.value.channel.channel_id.value,command.id.value)
                        ensureActive();if(pending?.command!=command)return@launch
                        if(outcome is ApiResult.Success) {
                            pending=null
                            if(template?.let {it.id==body.value.session && it.channel?.channel_id==body.value.channel.channel_id}==true && host.activeRoute==null) {
                                template=null;launched=null;state=state.copy(session=null)
                            }
                            if(phase(command,"exit-channel") && host.localMutationSequence==input && host.activeRoute==null)
                                sourceExit=SourceExit(command,host.launchId,host.nativeGeneration,input)
                            complete(command,CommandResult.Ok)
                        } else failPending(channelFailure(outcome))
                    }
                }
            }
            is CommandBody.LoadChannel -> {
                if(phase(command,"restore-channel") && !restoreCurrent(command,body.value)) {reject(command,"Playback changed on the original device.");return}
                if(!phase(command,"restore-channel")) sourceExit=null
                val port=channels ?: return reject(command,"Channel playback is unavailable.")
                if(body.value.start==Start.Prepare) {reject(command,"Channel handoff cannot prepare an ordinary follower.");return}
                cancelLoads();pending=Pending(command,nowUs())
                load=scope.launch {
                    val outcome=port.resumeChannel(body.value.channel.channel_id.value,body.value.channel.kind==ChannelKind.Personal,body.value.start==Start.Paused,command.id.value,body.value.track_intent?.preferences())
                    ensureActive();if(pending?.command!=command)return@launch
                    if(outcome is ApiResult.Success) pending?.channelSettled=true else failPending(channelFailure(outcome))
                }
            }
            is CommandBody.Load -> {
                val value=body.value
                if(template?.let { it.id==value.session && it.role==Role.Leader && (it.owner_rev.value>value.owner_rev.value || (value.start==Start.Prepare && it.owner_rev.value>=value.owner_rev.value)) }==true) { reject(command,"Playback changed"); return }
                stop()
                template=Session(value.session,value.owner_rev,value.item,Rendering.Loading,Timeline(boot(),nowUs().toULong(),0u,0),value.role,value.queue,track_intent=value.track_intent)
                pending=Pending(command,nowUs())
                load=scope.launch {
                    val resolved=admit(value.item)
                    ensureActive()
                    if(pending?.command!=command) return@launch
                    if(resolved is PlaybackAdmission.Refused) { refuseLoad(command,"remote_target",resolved.failure); return@launch }
                    val target=(resolved as PlaybackAdmission.Ready).value
                    val position=when(val from=value.from) { From.Start -> 0.0; is From.At -> from.value.us.toDouble()/1_000_000 }
                    val launch=host.launchReceived(target,position,startPaused=value.start!=Start.Playing,tracks=value.track_intent?.preferences() ?: PlaybackTrackPreferences())
                    if(launch is PlaybackAdmission.Refused) { refuseLoad(command,"remote_launch",launch.failure); return@launch }
                    launched=host.launchId
                    state=state.copy(session=template); publish()
                }
            }
            is CommandBody.Discard -> { val value=body.value; if(template?.let { it.id==value.session && it.item==value.item && it.role==Role.Follower }==true) stop(); complete(command,CommandResult.Ok) }
            is CommandBody.Release -> { val value=body.value; if(template?.let { it.id==value.session && it.owner_rev.value<value.below_rev.value }==true) stop(); complete(command,CommandResult.Ok) }
            is CommandBody.Adopt -> {
                val value=body.value
                if(launched!=host.launchId || host.activeRoute?.logicalMediaId!=value.item.id.value ||
                    state.session?.let { it.id==value.session && it.item==value.item }!=true ||
                    (pending?.command?.body is CommandBody.Load && state.session?.rendering !in setOf(Rendering.Playing,Rendering.Paused)) ||
                    template?.let { it.id==value.session && it.item==value.item && it.owner_rev.value<=value.owner_rev.value }!=true) { reject(command,"Playback changed"); return }
                restoreOutput()
                template=template?.copy(owner_rev=value.owner_rev,role=Role.Leader)
                val end=host.retainedNativeEnd(host.launchId,host.nativeGeneration)
                if(end!=null) {
                    // This output positively ended while it was only a follower.
                    // Publish its accepted authority before queue capture checks
                    // the role, and acknowledge promotion before retiring it.
                    state=state.copy(session=template)
                    pending=null
                    complete(command,CommandResult.Ok)
                    host.resumeRetainedNativeEnd(end.launch,end.generation)
                } else pending=Pending(command,nowUs())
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
                val following=(pending?.command?.body as? CommandBody.Follow)?.value
                if(value.action is Action.Next && template?.channel!=null) {
                    if(template?.item?.id!=value.action.value.from_item) {reject(command,"Channel item changed.");return}
                    pending=Pending(command,nowUs());host.nextChannelItem();return
                }
                if(value.action is Action.Next) {
                    val current=template!!
                    val next=current.queue.firstOrNull()
                    if(current.item.id!=value.action.value.from_item || next==null) { reject(command,"There is no next item."); return }
                    val load=Load(current.id,current.owner_rev,next,From.Start,Start.Playing,current.queue.drop(1),current.role)
                    command(command.copy(body=CommandBody.Load(load)))
                    return
                }
                if(value.action is Action.Seek && template?.item?.id!=value.action.value.item) { reject(command,"Playback changed"); return }
                // The host calls beforeEffect only after native admission.
                // Install a seek before its setter can deliver EOF inline, and
                // never overwrite cancellation triggered by the input fence.
                val originalPending=pending
                val originalOwner=template!!
                val originalLaunch=host.launchId
                val originalGeneration=host.nativeGeneration
                var seekPending: Pending?=null
                fun ownerCurrent()=template?.let {it.id==originalOwner.id && it.owner_rev==originalOwner.owner_rev && it.item==originalOwner.item}==true &&
                    host.launchId==originalLaunch && host.nativeGeneration==originalGeneration &&
                    (pending===originalPending || seekPending!=null && pending===seekPending)
                val beforeEffect={
                    host.beforeLocalMutation()
                    if(ownerCurrent()) {
                        seekPending=(value.action as? Action.Seek)?.let {
                            Pending(command,nowUs(),seek=SeekFence(originalOwner.id,originalOwner.owner_rev,originalOwner.item,originalLaunch,originalGeneration,host.localMutationSequence))
                        }
                        if(seekPending!=null) pending=seekPending
                    }
                }
                val applied=when(val action=value.action) {
                    Action.Play -> host.dispatchControl(PlaybackControl.SetPlaying(true),origin=PlaybackInputOrigin.Receiver,stillCurrent=::ownerCurrent,beforeEffect=beforeEffect)
                    Action.Pause -> host.dispatchControl(PlaybackControl.SetPlaying(false),origin=PlaybackInputOrigin.Receiver,stillCurrent=::ownerCurrent,beforeEffect=beforeEffect)
                    is Action.Seek -> {
                        val requested=(action.value.us/1000u).toLong()
                        val effective=host.player?.duration?.takeIf {it>0}?.let {requested.coerceAtMost(it)} ?: requested
                        host.dispatchControl(PlaybackControl.Seek(effective),origin=PlaybackInputOrigin.Receiver,stillCurrent=::ownerCurrent,beforeEffect=beforeEffect)
                    }
                    is Action.Next -> false
                }
                if(applied) {
                    if(seekPending==null && ownerCurrent()) pending=Pending(command,nowUs())
                    if(following!=null && host.launchId==originalLaunch && host.nativeGeneration==originalGeneration) {
                        // Fallback replaces Follow, so its fade can no longer
                        // restore acquisition gain. Do so before awaiting native
                        // confirmation, even if promotion later fails.
                        aligned=null
                        restoreOutput()
                        host.setOrdinaryRate(following.timeline.rate_ppm.takeIf {it>0}?.div(1_000_000f) ?: 1f)
                    }
                } else {
                    if(pending===seekPending) pending=null
                    reject(command,"Playback control could not be applied.")
                }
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
            if(old.command.body is CommandBody.Load) { stop();reject(old.command,"Playback request timed out.") }
            else failPending("Playback request timed out.")
        }
        if(pending==null && queue.isNotEmpty()) command(queue.removeFirst())
    }
    suspend fun sample(roster: RosterPayload?) {
        tick()
        val native=sampleFacts()
        val active=host.activeRoute
        val channelLoad=(pending?.command?.body as? CommandBody.LoadChannel)?.value
        val channel=channels?.currentChannel()?.let {ChannelSession(Id(it.channelId),if(it.personal) ChannelKind.Personal else ChannelKind.Finite,it.title)}
        if(channelLoad!=null && pending?.channelSettled==true && active!=null && channel?.channel_id==channelLoad.channel.channel_id) {
            launched=host.launchId
            template=Session(channelLoad.session,channelLoad.owner_rev,Item(Id(active.logicalMediaId),Kind.Video),Rendering.Loading,Timeline(boot(),nowUs().toULong(),0u,0),channel=channelLoad.channel,track_intent=channelLoad.track_intent)
        }
        if(active!=null && launched!=host.launchId && channelLoad==null) {
            val continuing=template?.takeIf {it.channel!=null && it.channel.channel_id==channel?.channel_id}
            if(continuing==null) cancelLoads()
            launched=host.launchId
            template=if(continuing!=null) continuing.copy(item=Item(Id(active.logicalMediaId),Kind.Video),channel=channel)
                else Session(Id(UUID.randomUUID().toString()),OwnerRev(1u),Item(Id(active.logicalMediaId),Kind.Video),Rendering.Loading,Timeline(boot(),nowUs().toULong(),0u,0),channel=channel)
        }
        val template=template?.takeIf {channelLoad==null || pending?.channelSettled==true && channel?.channel_id==channelLoad.channel.channel_id}
        if(native!=null && template!=null && native.launch==host.launchId && native.launch==launched && native.logicalId==template.item.id.value && native.sampledUs!=lastSample) {
            lastSample=native.sampledUs
            val server=clock.server(native.sampledUs) ?: return
            val rendering=when { native.loading -> Rendering.Loading; native.playing && native.rendered -> Rendering.Playing; native.paused && native.rendered -> Rendering.Paused; else -> Rendering.Buffering }
            val rate=if(rendering==Rendering.Playing) (native.rate*1_000_000).toInt() else 0
            val position=native.positionUs ?: template.timeline.position_us.toLong()
            val outputs=roster?.devices.orEmpty().mapNotNull { d -> d.state.session?.takeIf { it.id==template.id }?.let { Output(d.key,it.role) } }.take(2)
            val timeline=if(rendering==Rendering.Loading && lastPublished.session?.let { it.id==template.id && it.item==template.item && it.rendering==Rendering.Loading }==true)
                lastPublished.session!!.timeline else Timeline(boot(),server.toULong(),position.toULong(),rate)
            val actual=template.copy(rendering=rendering,timeline=timeline,outputs=outputs,duration_us=native.durationUs?.toULong() ?: template.duration_us,track_intent=host.trackIntent?.intent() ?: template.track_intent)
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
                    is CommandBody.LoadChannel -> p.channelSettled && actual.channel?.channel_id==body.value.channel.channel_id &&
                        (if(body.value.start==Start.Paused) rendering==Rendering.Paused else rendering==Rendering.Playing)
                    is CommandBody.ExitChannel -> false
                    is CommandBody.Adopt -> actual.role==Role.Leader && rendering in setOf(Rendering.Playing,Rendering.Paused)
                    is CommandBody.Control -> when(val action=body.value.action) { Action.Play -> rendering==Rendering.Playing; Action.Pause -> rendering==Rendering.Paused; is Action.Seek -> {
                        val requested=action.value.us.coerceAtMost(Long.MAX_VALUE.toULong()).toLong()
                        val effective=native.durationUs?.takeIf {it>0}?.let {requested.coerceAtMost(it)} ?: requested
                        p.seek?.let {it.launch==native.launch && it.generation==host.nativeGeneration && it.input==host.localMutationSequence &&
                            it.session==actual.id && it.owner==actual.owner_rev && it.item==actual.item}==true && abs(position-effective)<250_000
                    }; is Action.Next -> actual.channel!=null && actual.item.id!=action.value.from_item }
                    is CommandBody.Follow -> follow(p,body.value.timeline,rendering,native,server)
                    is CommandBody.Volume -> abs(native.volume-body.value.ppm.toFloat()/1_000_000)<0.001f
                    else -> false
                }
                if(done) { p.acquisition?.let { finishFollow(p,it) } ?: run { pending=null; complete(p.command,CommandResult.Ok) } }
                else if(native.failure!=null) failPending(native.failure)
            }
        } else if(active==null && load?.isActive!=true && channelLoad==null && pending?.command?.body !is CommandBody.ExitChannel) { cancelLoads(); this.template=null; launched=null; if(state.session!=null) { state=state.copy(session=null); publish() } }
        val failure=(host.state.value as? PlaybackPlayerState.Error)?.failure?.message
        if(failure!=null) failPending(failure)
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

private fun channelFailure(value: ApiResult<*>): String = when(value) {
    is ApiResult.HttpError -> value.message
    is ApiResult.NetworkError -> value.message
    is ApiResult.ServerError -> value.message
    is ApiResult.ParseError -> value.message
    else -> "Channel playback could not be confirmed."
}

internal class RemoteSeriesContinuation(val current: () -> Boolean, val installed: (PlaybackRouteContract) -> Unit)
