package com.ferrex.android.core.remote

import com.ferrex.android.core.playback.*
import com.ferrex.android.core.api.ApiResult
import com.ferrex.remote.core.*
import kotlinx.coroutines.*
import kotlin.math.abs
import java.util.UUID

/** The host is the sole playback owner. This adapter contains no Media3 API or alternate runtime. */
internal class RemoteAdapter(private val host: PlaybackSessionHost,private val scope: CoroutineScope,
    /** This boot's clock and connection fence; absent before Welcome. */
    private val clock: () -> RemoteClock?,private val connection: () -> RemoteContext?,
    private val boot: () -> Uuid,private val nowUs: () -> Long,
    private val admit: suspend (Item) -> PlaybackAdmission<BoundPlaybackTarget>,private val output: (DeviceState) -> Unit,
    private val result: (Command,CommandResult) -> Unit, private val initial: DeviceState,
    private val sampleFacts: suspend () -> OrdinaryPlaybackFacts? = { host.sampleOrdinaryPlayback() },
    private val overflow: () -> Unit = {},
    /** How uncertain the current audio route's own latency reporting is (e.g. Bluetooth). */
    private val outputUncertaintyUs: () -> Long = { 0 },
    private val channels: ChannelRemotePlaybackPort? = null) {
    /** One muted acquisition against the leader's timeline, held in Rust (FollowHandle).
     *  `context` is its first Follow's fence for its whole life; refreshes retarget it. */
    private class Follower(val follow: CommandBody.Follow,val handle: FollowHandle,val context: FollowContext,
        /** The latest server time handed to `handle`. */
        private var serverUs: ULong) {
        var done=false
        var measured: PlaybackTimeline?=null
        var steppedUs=0L
        /** Mapped server time steps back when a better Pong lands, and Rust drops a step or a
         *  refresh behind the latest time it saw; hand it no earlier instant, so acquisition
         *  time holds still until the mapping catches up instead of losing a refresh. */
        fun at(nowUs: Long): ULong = maxOf(nowUs.toULongUs(),serverUs).also { serverUs=it }
    }
    /** Follow only: muted acquisition against the leader's timeline. */
    private data class Pending(val command: Command,var applied: Long,var follower: Follower?=null,var channelSettled: Boolean=false,
        val seek: SeekFence?=null)
    private data class SeekFence(val session: SessionId,val owner: OwnerRev,val item: Item,val launch: Long,val generation: Long,val input: Long)
    /** Native latency learned on this output across moves (Rust returns it with every step).
     *  Seeded from a current phone, where a Media3 start lands 446-478 ms after the request. */
    private var lead=Lead(460_000u,460_000u,1_000_000u,1_000_000u,false,false,false)
    internal var party: WatchParty? = null
    fun newPartyFollower(room: PartySnapshot) =
        PartyFollowerHandle(room.timeline, lead, true).also { it.near(room.near) }
    fun applyPartyActions(actions: List<Act>, current: () -> Boolean) { apply(actions, current) }
    fun restorePartyOutput() { restoreOutput(); host.setPace(0) }
    private var fadeStart: Long?=null
    /** A finished acquisition stays with its follower so a re-sent Follow does not re-acquire. */
    private var aligned: Follower?=null
    val following get() = pending?.command?.body is CommandBody.Follow
    internal val sharedPlayback get() = shared || following || template?.role == Role.FOLLOWER ||
        party?.retained == true || pending != null || load?.isActive == true ||
        sourceExit != null || catalog != null || queue.isNotEmpty()
    /** Only an installed local decoder can report its own observations.
     * A roster position, control surface or muted acquisition cannot. */
    internal fun sharedObservation(): Boolean {
        val session = template ?: return false
        if (pending != null || load?.isActive == true || sourceExit != null || catalog != null ||
            queue.isNotEmpty() || fadeStart != null || launched != host.launchId || session.channel != null ||
            session.item.id != host.activeRoute?.logicalMediaId || connection() == null
        ) return false
        return if (party?.retained == true) party?.observesStory() == true
            else shared || session.role == Role.FOLLOWER
    }
    var state=initial
        private set
    private var template: Session?=null
    private var pending: Pending?=null
    private var load: Job?=null
    private var catalog: CatalogOutput? = null
    val videoOutput get() = catalog?.takeIf { it.target != null }
    private var launched: Long?=null

    fun attachCatalog(output: CatalogOutput): Boolean {
        if (catalog != null || host.activeRoute != null || load?.isActive == true || pending != null ||
            queue.isNotEmpty() || channels?.currentChannel() != null ||
            (if (output.ticket != null) party?.acceptCatalog(output) != true else party?.retained == true) ||
            template?.role == Role.FOLLOWER || sourceExit != null) return false
        template = null
        launched = null
        shared = false
        catalog = output
        if (output.ticket != null) party?.attachedCatalog(output)
        state = state.copy(session = null, acceptsRemoteStart = false)
        publish()
        return true
    }

    fun detachCatalog(output: CatalogOutput? = catalog, revoked: Boolean = false) {
        if (output == null || catalog !== output) return
        catalog = null
        party?.detachedCatalog(output)
        state = state.copy(session = null)
        if (revoked) output.revoke()
        val outstanding = listOfNotNull(pending?.command) + queue
        pending = null
        queue.clear()
        outstanding.forEach { reject(it, "Playback is no longer active.") }
        publish()
    }

    private fun sampleCatalog(output: CatalogOutput) {
        val facts = output.observe()
        if (host.activeRoute != null || (party?.active == true && output.target == null) || facts == null) {
            detachCatalog(output, revoked = true)
            return
        }
        val at = nowUs()
        val old = lastPublished.session
        val rate = if (facts.rendering == Rendering.PLAYING) 1_000_000 else 0
        val mapped = clock()?.sample(at, at, at, facts.positionMs.coerceIn(0, Long.MAX_VALUE / 1000) * 1000,
            rate, old?.timeline, false) ?: return
        if (output.target != null) party?.observeCatalog(output, facts, mapped, at)
        if (catalog !== output) return
        val session = output.current(boot(), mapped.observedUs, facts)
        state = state.copy(session = session, volumePpm = (facts.gain * 1_000_000).toUInt())
        if (publicationNeeded(lastPublished, state, mapped.needsState)) publish()
        pending?.takeIf { at > it.applied && output.confirmed(it.command.body, facts) }?.let {
            pending = null
            complete(it.command, CommandResult.Ok)
        }
    }

    private data class SourceExit(val command: Command,val launch: Long,val native: Long,val input: Long)
    private var sourceExit: SourceExit?=null
    private fun phase(command: Command,label: String)=command.intent?.let {command.id==remoteCommandId(boot(),it,label)}==true
    private fun restoreCurrent(command: Command,value: CommandBody.LoadChannel): Boolean {
        val exit=sourceExit ?: return false
        val previous=exit.command.body as? CommandBody.ExitChannel ?: return false
        return command.intent!=null && command.intent==exit.command.intent && value.session==previous.session && value.channel==previous.channel &&
            host.launchId==exit.launch && host.nativeGeneration==exit.native && host.localMutationSequence==exit.input && host.activeRoute==null
    }
    private fun channelCancellationMatches(load: Command,exit: Command): Boolean {
        val value=load.body as? CommandBody.LoadChannel ?: return false
        val target=exit.body as? CommandBody.ExitChannel ?: return false
        return value.session==target.session && value.channel.channelId==target.channel.channelId && load.intent==exit.intent
    }
    /** Retire only this phase's pending/queued acquisition; newer intents retain their place. */
    private fun cancelChannelLoads(exit: Command): Pair<Boolean,Boolean> {
        val active=pending?.command?.takeIf {channelCancellationMatches(it,exit)}
        val cancelled=listOfNotNull(active)+queue.filter {channelCancellationMatches(it,exit)}
        if(cancelled.isEmpty())return false to false
        if(active!=null) {load?.cancel();load=null;pending=null}
        queue.removeAll {channelCancellationMatches(it,exit)}
        cancelled.forEach {reject(it,"Playback was closed on this device.");channels?.cancelRemoteCommand(it.id)}
        return (active!=null) to true
    }
    private var receipts=ArrayDeque<Pair<Command,CommandResult>>()
    private val queue=ArrayDeque<Command>()
    private val arrivals=linkedMapOf<Uuid,Pair<Long,Boolean>>()
    private val loading=mutableSetOf<Uuid>()
    private var lastSample: Long?=null
    private var discontinuityAt: Long?=null
    fun discontinuity() { discontinuityAt=nowUs() }
    /** Called synchronously by the host before its EOF continuation retires the old item. */
    fun nativePlaybackEnded(end: NativePlaybackEnd) {
        val p=pending ?: return
        val fence=p.seek ?: return
        val control=p.command.body as? CommandBody.Control ?: return
        val seek=control.action as? Action.Seek ?: return
        val owner=template ?: return
        if(control.session!=fence.session || seek.item!=fence.item.id || owner.id!=fence.session || owner.ownerRev!=fence.owner || owner.item!=fence.item ||
            end.launch!=fence.launch || host.launchId!=fence.launch || end.generation!=fence.generation || host.nativeGeneration!=fence.generation ||
            host.localMutationSequence!=fence.input || host.activeRoute!=end.route || end.route.logicalMediaId!=fence.item.id) return
        val duration=end.durationMs.takeIf {it>0}?.toULong()?.times(1000uL)
        val reachedTarget=abs(end.positionMs.coerceIn(0,Long.MAX_VALUE/1000)*1000-seek.us.coerceAtMost(Long.MAX_VALUE.toULong()).toLong())<250_000
        if((duration!=null && seek.us>=duration) || reachedTarget) {
            pending=null
            complete(p.command,CommandResult.Ok)
        }
    }

    /** A continuation consumes only the existing rendering owner, never a follower. */
    fun captureSeriesContinuation(expectedLaunch: Long, route: PlaybackRouteContract): RemoteSeriesContinuation? {
        val session=template?.takeIf {it.channel==null && it.role==Role.LEADER && it.item.id==route.logicalMediaId} ?: return null
        val localInput=host.localMutationSequence
        fun sameOwner()=template?.let {it.id==session.id && it.ownerRev==session.ownerRev && it.item==session.item && it.role==Role.LEADER}==true
        fun current()=sameOwner() && host.localMutationSequence==localInput && host.launchId==expectedLaunch && host.activeRoute==route
        if(!current())return null
        return RemoteSeriesContinuation(::current) { next ->
            if(sameOwner() && host.activeRoute==next && host.launchId!=expectedLaunch) {
                template=session.copy(item=Item(next.logicalMediaId,session.item.kind),queue=emptyList(),rendering=Rendering.LOADING,
                    timeline=PlaybackTimeline(boot(),clock()?.server(nowUs())?.toULongUs() ?: 0u,(next.initialStartPositionMs*1000).toULongUs(),0),durationUs=null)
                launched=host.launchId;state=state.copy(session=template);publish();discontinuity()
            }
        }
    }
    fun publishQueue(route: PlaybackRouteContract, items: List<Item>) {
        val current=template?.takeIf {it.channel==null && it.role==Role.LEADER && host.activeRoute==route && it.item.id==route.logicalMediaId} ?: return
        val queue=items.take(64)
        if(current.queue!=queue) {template=current.copy(queue=queue);state=state.copy(session=state.session?.takeIf {it.id==current.id}?.copy(queue=queue));publish()}
    }

    private var lastPublished=initial
    var shared=false
        private set
    /** Receipts Rust wrote while consuming this controller's intents. */
    fun remembered(next: DeviceState) { state=state.copy(lastIntents=next.lastIntents); publish() }
    fun availability(accepting: Boolean,background: Boolean) { val next=state.copy(acceptsRemoteStart=accepting && catalog == null,background=background); if(next!=state) { state=next; publish() } }
    private fun publish() { lastPublished=state; output(state) }
    private fun restoreOutput() { fadeStart=null; host.setOutputGain(1f) }
    /** A cancelled native load is terminal on this process, including across link reconnects. */
    private fun cancelLoads() {
        val cancelled=listOfNotNull(pending?.command).plus(queue).filter { it.body is CommandBody.Load || it.body is CommandBody.LoadChannel || it.body is CommandBody.ExitChannel }.distinctBy { it.id }
        load?.cancel(); load=null; pending=null; queue.clear()
        cancelled.forEach {
            // Receipt first, then cancellation of the same retained channel operation.
            reject(it,"Playback was closed on this device.")
            if(it.body is CommandBody.LoadChannel || it.body is CommandBody.ExitChannel) channels?.cancelRemoteCommand(it.id)
        }
    }
    private fun stop() {
        // Retire adapter authority before touching a broken native output. Each
        // cleanup step can fail independently; none may leave an old follower
        // installed so that every subsequent Welcome repeats the same failure.
        sourceExit=null;fadeStart=null;retire(aligned);aligned=null;launched=null;template=null
        state=state.copy(session=null)
        try { cancelLoads() } finally {
            try { restoreOutput() } finally {
                try { host.finish(priorityStop=true) } finally { publish() }
            }
        }
    }
    fun cancelUnpromoted() {
        if(template?.role==Role.FOLLOWER || load?.isActive==true || pending?.command?.body is CommandBody.Load || pending?.command?.body is CommandBody.LoadChannel) stop() else cancelLoads()
    }
    fun localSelection() {
        detachCatalog(revoked = true)
        sourceExit=null
        if(template?.role==Role.FOLLOWER || load?.isActive==true || pending?.command?.body is CommandBody.Load || pending?.command?.body is CommandBody.LoadChannel) stop()
        else cancelLoads()
    }
    fun identityChanged() { detachCatalog(revoked = true); sourceExit=null;cancelUnpromoted(); host.finish(authorized=false,priorityStop=true); template=null; launched=null; pending=null; state=initial; publish() }
    fun reset() { cancelUnpromoted() }
    private fun complete(command: Command,value: CommandResult) {
        if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","result command=${command.id} ok=${value==CommandResult.Ok} local_us=${nowUs()}")
        val body=command.body
        val final=body !is CommandBody.Follow && body !is CommandBody.Discard && body !is CommandBody.Release && body !is CommandBody.ExitChannel && (body !is CommandBody.LoadChannel || phase(command,"load-channel") && state.session?.let {it.id==body.session && it.ownerRev==body.ownerRev && it.channel==body.channel && it.role==Role.LEADER && it.rendering in setOf(Rendering.PLAYING,Rendering.PAUSED)}==true) && !(body is CommandBody.Load && body.start==Start.PREPARE) &&
            (body !is CommandBody.Adopt || state.session?.let { it.id==body.session && it.item==body.item && it.ownerRev==body.ownerRev && it.role==Role.LEADER && it.rendering in setOf(Rendering.PLAYING,Rendering.PAUSED) }==true)
        command.intent?.takeIf { final && state.lastIntents.none { old -> old.intent==it } }?.let {
            val outcome=if(value==CommandResult.Ok) IntentOutcome.Done else IntentOutcome.Failed(FailedReason.LoadFailed((value as CommandResult.Err).detail))
            state=state.copy(lastIntents=(state.lastIntents+Remembered(it,outcome)).takeLast(64))
        }
        publish(); result(command,value)
        receipts.removeAll { it.first.id==command.id }
        if(receipts.size==64) receipts.removeFirst()
        if(body !is CommandBody.Release && body !is CommandBody.Discard && body !is CommandBody.Adopt) receipts.addLast(command to value)
    }
    private fun reject(command: Command,message: String) = complete(command,CommandResult.Err(message.take(256)))
    private fun failPending(message: String) {
        val failed=pending ?: return
        val body=failed.command.body
        val installed=(body as? CommandBody.LoadChannel)?.let { load ->
            template?.let { it.id==load.session && it.channel?.channelId==load.channel.channelId && launched==host.launchId }==true
        }==true
        pending=null;load?.cancel();load=null
        if(body is CommandBody.Follow) {
            retire(failed.follower);retire(aligned);aligned=null
            restoreOutput()
            host.setOrdinaryRate(body.timeline.ratePpm.takeIf {it>0}?.div(1_000_000f) ?: 1f)
        }
        reject(failed.command,message)
        if(body is CommandBody.LoadChannel || body is CommandBody.ExitChannel) channels?.cancelRemoteCommand(failed.command.id)
        if(installed) {restoreOutput();retire(aligned);aligned=null;launched=null;template=null;host.finish(priorityStop=true);state=state.copy(session=null);publish()}
    }
    private fun refuseLoad(command: Command, stage: String, failure: PlaybackAdmissionFailure) {
        playbackAdmissionRefused(stage, failure.code)
        pending=null
        reject(command, failure.message)
    }
    private fun expired(command: Command): Boolean {
        if(command.body is CommandBody.Release || command.body is CommandBody.Discard) return false
        val arrival=arrivals[command.id] ?: (nowUs() to (command.body is CommandBody.Control || command.body is CommandBody.Volume))
        val elapsed=nowUs()-arrival.first
        val bound=if(arrival.second) 5_000_000L else if(command.id in loading) 45_000_000L else 20_000_000L
        return elapsed>=bound
    }
    fun command(command: Command) {
        if(command.id !in arrivals) { if(arrivals.size>=256) { val oldest=arrivals.keys.first { id -> id!=pending?.command?.id && queue.none { it.id==id } };arrivals.remove(oldest);loading.remove(oldest) }; arrivals[command.id]=nowUs() to (command.body is CommandBody.Control || command.body is CommandBody.Volume) }
        receipts.firstOrNull { it.first.id==command.id && (command.body !is CommandBody.Follow || it.first==command) }?.let { publish(); result(command,it.second); return }
        if(expired(command) && command.body !is CommandBody.Adopt) { reject(command,"Playback request timed out."); return }
        if(pending?.command?.let { it.id==command.id && (command.body !is CommandBody.Follow || it==command) }==true || queue.contains(command)) return
        catalog?.let { output ->
            if (command.body !is CommandBody.Control && command.body !is CommandBody.Volume) {
                reject(command, "Playback stays on this device.")
            } else if (pending != null) {
                if (queue.size < 64) queue.addLast(command) else reject(command, "Too many pending controls.")
            } else if (host.activeRoute == null && party?.active != true && output.apply(command.body)) {
                pending = Pending(command, nowUs())
            } else reject(command, "This control is unavailable.")
            return
        }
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
                val originalId=original?.id ?: command.intent?.let {remoteCommandId(boot(),it,if(source!=null) "restore-channel" else "load-channel")}
                val (cancelledPending,cancelledAny)=cancelChannelLoads(command)
                if(phase(command,"cancel-channel")) {
                    if(source!=null) sourceExit=null
                    if(original==null && originalId!=null) reject(command.copy(id=originalId),"Playback was closed on this device.")
                }
                // A queued phase was positively never dispatched. Its cached Err
                // retires that exact admission before acknowledging NoEffect.
                if(cancelledAny && !cancelledPending && originalPending==null && originalReceipt==null) {complete(command,CommandResult.Ok);return}
                if(cleanup && pending!=null) {
                    originalId?.let {channels?.cancelRemoteCommand(it)}
                    reject(command,"A newer playback request superseded this move.");return
                }
                val port=channels ?: return reject(command,"Channel playback is unavailable.")
                if(!cleanup && template?.let {it.id==body.session && it.channel?.channelId==body.channel.channelId}!=true) {reject(command,"Channel playback changed.");return}
                pending=Pending(command,nowUs())
                val input=host.localMutationSequence
                load=scope.launch {
                    if(cleanup) {
                        if(originalId==null) {failPending("The original channel action is unavailable.");return@launch}
                        val outcome=port.cancelAndExitChannel(body.channel.channelId,originalId,command.id)
                        ensureActive();if(pending?.command!=command)return@launch
                        if(outcome is ApiResult.Success && outcome.data!=ChannelCancellationDisposition.Superseded) {
                            pending=null
                            if(template?.let {it.id==body.session && it.channel?.channelId==body.channel.channelId}==true && host.activeRoute==null) {
                                template=null;launched=null;state=state.copy(session=null)
                            }
                            complete(command,CommandResult.Ok)
                        } else failPending(if(outcome is ApiResult.Success) "A newer channel action superseded this move." else channelFailure(outcome))
                    } else {
                        val outcome=port.exitChannel(body.channel.channelId,command.id)
                        ensureActive();if(pending?.command!=command)return@launch
                        if(outcome is ApiResult.Success) {
                            pending=null
                            if(template?.let {it.id==body.session && it.channel?.channelId==body.channel.channelId}==true && host.activeRoute==null) {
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
                if(phase(command,"restore-channel") && !restoreCurrent(command,body)) {reject(command,"Playback changed on the original device.");return}
                if(!phase(command,"restore-channel")) sourceExit=null
                val port=channels ?: return reject(command,"Channel playback is unavailable.")
                if(body.start==Start.PREPARE) {reject(command,"Channel handoff cannot prepare an ordinary follower.");return}
                cancelLoads();pending=Pending(command,nowUs())
                load=scope.launch {
                    val outcome=port.resumeChannel(body.channel.channelId,body.channel.kind==ChannelKind.PERSONAL,body.start==Start.PAUSED,command.id,body.trackIntent?.preferences())
                    ensureActive();if(pending?.command!=command)return@launch
                    if(outcome is ApiResult.Success) pending?.channelSettled=true else failPending(channelFailure(outcome))
                }
            }
            is CommandBody.Load -> {
                if(template?.let { it.id==body.session && it.role==Role.LEADER && (it.ownerRev>body.ownerRev || (body.start==Start.PREPARE && it.ownerRev>=body.ownerRev)) }==true) { reject(command,"Playback changed"); return }
                stop()
                template=session(body.session,body.ownerRev,body.item,Rendering.LOADING,PlaybackTimeline(boot(),nowUs().toULongUs(),0u,0),body.role,body.queue,trackIntent=body.trackIntent)
                pending=Pending(command,nowUs())
                load=scope.launch {
                    val resolved=admit(body.item)
                    ensureActive()
                    if(pending?.command!=command) return@launch
                    if(resolved is PlaybackAdmission.Refused) { refuseLoad(command,"remote_target",resolved.failure); return@launch }
                    val target=(resolved as PlaybackAdmission.Ready).value
                    val position=when(val from=body.from) { From.Start -> 0.0; is From.At -> from.us.toDouble()/1_000_000 }
                    val launch=host.launchReceived(target,position,startPaused=body.start!=Start.PLAYING,tracks=body.trackIntent?.preferences() ?: PlaybackTrackPreferences())
                    if(launch is PlaybackAdmission.Refused) { refuseLoad(command,"remote_launch",launch.failure); return@launch }
                    launched=host.launchId
                    state=state.copy(session=template); publish()
                }
            }
            is CommandBody.Discard -> { if(template?.let { it.id==body.session && it.item==body.item && it.role==Role.FOLLOWER }==true) stop(); complete(command,CommandResult.Ok) }
            is CommandBody.Release -> { if(template?.let { it.id==body.session && it.ownerRev<body.belowRev }==true) stop(); complete(command,CommandResult.Ok) }
            is CommandBody.Adopt -> {
                if(launched!=host.launchId || host.activeRoute?.logicalMediaId!=body.item.id ||
                    state.session?.let { it.id==body.session && it.item==body.item }!=true ||
                    (pending?.command?.body is CommandBody.Load && state.session?.rendering !in setOf(Rendering.PLAYING,Rendering.PAUSED)) ||
                    template?.let { it.id==body.session && it.item==body.item && it.ownerRev<=body.ownerRev }!=true) { reject(command,"Playback changed"); return }
                restoreOutput()
                template=template?.copy(ownerRev=body.ownerRev,role=Role.LEADER)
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
            is CommandBody.Follow -> {
                if(template?.let { it.id==body.session && it.item==body.item && it.role==Role.FOLLOWER }!=true) { reject(command,"Playback changed"); return }
                // A refresh of the same leader keeps acquisition progress; an
                // equivalent timeline keeps a finished acquisition finished.
                val now=clock()?.server(nowUs())
                var previous=(pending?.takeIf { old -> (old.command.body as? CommandBody.Follow)?.let {
                    it.session==body.session && it.item==body.item }==true }?.follower
                    ?: aligned?.takeIf { it.follow.session==body.session && it.follow.item==body.item })
                    ?.takeIf { now!=null && it.follow.timeline.clockId==body.timeline.clockId }
                val finished=previous?.done==true
                if(previous!=null && now!=null) {
                    if(previous.handle.retarget(previous.context,body.timeline,previous.at(now))) {
                        // Learn at once whether the refreshed leader keeps it finished; a restart acts now.
                        if(step(previous,now,null)) previous.done=true
                    } else {
                        // A refresh is never dropped: a follower Rust refuses gives way to a fresh one.
                        if(previous===aligned) aligned=null
                        retire(previous); previous=null
                    }
                }
                if(previous?.done==true) {
                    if(finished) { pending=null; complete(command,CommandResult.Ok) }
                    else finishFollow(Pending(command,nowUs(),previous),previous)
                    return
                }
                pending=Pending(command,nowUs(),previous)
            }
            is CommandBody.Control -> {
                if(template?.id!=body.session) { reject(command,"Playback changed"); return }
                val following=pending?.command?.body as? CommandBody.Follow
                val action=body.action
                if(action is Action.Next && template?.channel!=null) {
                    if(template?.item?.id!=action.fromItem) {reject(command,"Channel item changed.");return}
                    pending=Pending(command,nowUs());host.nextChannelItem();return
                }
                if(action is Action.Next) {
                    val current=template!!
                    val next=current.queue.firstOrNull()
                    if(current.item.id!=action.fromItem || next==null) { reject(command,"There is no next item."); return }
                    command(command.copy(body=CommandBody.Load(null,current.id,current.ownerRev,next,From.Start,Start.PLAYING,current.queue.drop(1),current.role,null,null)))
                    return
                }
                if(action is Action.Seek && template?.item?.id!=action.item) { reject(command,"Playback changed"); return }
                // The host calls beforeEffect only after native admission.
                // Install a seek before its setter can deliver EOF inline, and
                // never overwrite cancellation triggered by the input fence.
                val originalPending=pending
                val originalOwner=template!!
                val originalLaunch=host.launchId
                val originalGeneration=host.nativeGeneration
                var seekPending: Pending?=null
                fun ownerCurrent()=template?.let {it.id==originalOwner.id && it.ownerRev==originalOwner.ownerRev && it.item==originalOwner.item}==true &&
                    host.launchId==originalLaunch && host.nativeGeneration==originalGeneration &&
                    (pending===originalPending || seekPending!=null && pending===seekPending)
                val beforeEffect={
                    host.beforeLocalMutation()
                    if(ownerCurrent()) {
                        seekPending=(action as? Action.Seek)?.let {
                            Pending(command,nowUs(),seek=SeekFence(originalOwner.id,originalOwner.ownerRev,originalOwner.item,originalLaunch,originalGeneration,host.localMutationSequence))
                        }
                        if(seekPending!=null) pending=seekPending
                    }
                }
                val applied=when(action) {
                    Action.Play -> host.dispatchControl(PlaybackControl.SetPlaying(true),origin=PlaybackInputOrigin.Receiver,stillCurrent=::ownerCurrent,beforeEffect=beforeEffect)
                    Action.Pause -> host.dispatchControl(PlaybackControl.SetPlaying(false),origin=PlaybackInputOrigin.Receiver,stillCurrent=::ownerCurrent,beforeEffect=beforeEffect)
                    is Action.Seek -> {
                        val requested=(action.us/1000u).toLongUs()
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
                        retire(aligned);aligned=null
                        restoreOutput()
                        host.setOrdinaryRate(following.timeline.ratePpm.takeIf {it>0}?.div(1_000_000f) ?: 1f)
                    }
                } else {
                    if(pending===seekPending) pending=null
                    reject(command,"Playback control could not be applied.")
                }
            }
            is CommandBody.Volume -> { if(host.dispatchControl(PlaybackControl.Volume(body.ppm.toFloat()/1_000_000),origin=PlaybackInputOrigin.Receiver)) pending=Pending(command,nowUs()) else reject(command,"Volume could not be applied.") }
            is CommandBody.QueueNext -> { template=template?.copy(queue=(template!!.queue+body.item).take(64)); complete(command,CommandResult.Ok) }
        }
    }
    /** Main-loop deadlines remain live while a native queue observation is suspended. */
    fun tick() = tick(acquisition=true)
    private fun tick(acquisition: Boolean) {
        fadeStart?.let { start ->
            val gain=((nowUs()-start).toFloat()/FADE_US).coerceAtMost(1f)
            host.setOutputGain(gain)
            if(gain>=1f) fadeStart=null
        }
        // Acquisition timers (bursts, draining, fade) advance without samples too, at
        // most once per 10 ms across both loops and never beside a fresh sample's step.
        if(acquisition) pending?.let { p -> p.follower?.let { follower ->
            if(nowUs()-follower.steppedUs>=10_000) clock()?.server(nowUs())?.let { now ->
                if(step(follower,now,null)) finishFollow(p,follower)
            }
        } }
        pending?.takeIf { expired(it.command) }?.let { old ->
            if(old.command.body is CommandBody.Load) { stop();reject(old.command,"Playback request timed out.") }
            else failPending("Playback request timed out.")
        }
        if(pending==null && queue.isNotEmpty()) command(queue.removeFirst())
    }
    suspend fun sample(roster: RosterSnapshot?) {
        tick(acquisition=false)
        catalog?.let { sampleCatalog(it); return }
        val native=sampleFacts()
        if (catalog != null) return
        val active=host.activeRoute
        val channelLoad=pending?.command?.body as? CommandBody.LoadChannel
        val channel=channels?.currentChannel()?.let {ChannelSession(it.channelId,if(it.personal) ChannelKind.PERSONAL else ChannelKind.FINITE,it.title)}
        if(channelLoad!=null && pending?.channelSettled==true && active!=null && channel?.channelId==channelLoad.channel.channelId) {
            launched=host.launchId
            template=session(channelLoad.session,channelLoad.ownerRev,Item(active.logicalMediaId,Kind.VIDEO),Rendering.LOADING,PlaybackTimeline(boot(),nowUs().toULongUs(),0u,0),channel=channelLoad.channel,trackIntent=channelLoad.trackIntent)
        }
        if(active!=null && launched!=host.launchId && channelLoad==null) {
            val continuing=template?.takeIf {it.channel!=null && it.channel?.channelId==channel?.channelId}
            if(continuing==null) cancelLoads()
            launched=host.launchId
            template=if(continuing!=null) continuing.copy(item=Item(active.logicalMediaId,Kind.VIDEO),channel=channel)
                else session(UUID.randomUUID().toString(),1uL,Item(active.logicalMediaId,Kind.VIDEO),Rendering.LOADING,PlaybackTimeline(boot(),nowUs().toULongUs(),0u,0),channel=channel)
        }
        val template=template?.takeIf {channelLoad==null || pending?.channelSettled==true && channel?.channelId==channelLoad.channel.channelId}
        if(native!=null && template!=null && native.launch==host.launchId && native.launch==launched && native.logicalId==template.item.id && native.sampledUs!=lastSample) {
            lastSample=native.sampledUs
            val rendering=when { native.loading -> Rendering.LOADING; native.playing && native.rendered -> Rendering.PLAYING; native.paused && native.rendered -> Rendering.PAUSED; else -> Rendering.BUFFERING }
            val rate=if(rendering==Rendering.PLAYING) (native.rate*1_000_000).toInt() else 0
            val position=native.positionUs ?: template.timeline.positionUs.toLongUs()
            val outputs=roster?.devices.orEmpty().mapNotNull { d -> d.state.session?.takeIf { it.id==template.id }?.let { Output(d.key,it.role) } }.take(2)
            val sharing=(template.role==Role.FOLLOWER || outputs.size>1) && rendering!=Rendering.LOADING
            val published=lastPublished.session
            // Loading keeps the timeline it published; there is nothing new to judge.
            val held=rendering==Rendering.LOADING && published?.let { it.id==template.id && it.item==template.item && it.rendering==Rendering.LOADING }==true
            // The whole per-sample clock and publication work in one crossing of primitives:
            // the observation, the present and the request under one estimate, and whether the
            // sampled timeline has left the published one (a shared leader's 15 ms bound).
            val mapped=clock()?.sample(native.sampledUs,nowUs(),native.requestedUs,position,rate,published?.timeline,sharing && template.role==Role.LEADER) ?: return
            val server=mapped.observedUs.toLongUs()
            val timeline=if(held) published!!.timeline else PlaybackTimeline(boot(),server.toULongUs(),position.toULongUs(),rate)
            val actual=template.copy(rendering=rendering,timeline=timeline,outputs=outputs,durationUs=native.durationUs?.toULongUs() ?: template.durationUs,trackIntent=host.trackIntent?.intent() ?: template.trackIntent)
            this.template=actual
            shared=sharing
            if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","native session=${actual.id} role=${actual.role} server_us=$server position_us=$position requested_us=${native.requestedUs} sampled_us=${native.sampledUs} uncertainty_us=${native.uncertaintyUs} rendering=$rendering rate_ppm=$rate position_present=${native.positionUs!=null}")
            state=state.copy(session=actual,volumePpm=(native.volume*1_000_000).toUInt())
            val changed=discontinuityAt?.let { native.requestedUs>=it }==true
            if(changed) discontinuityAt=null
            // A shared leader republishes small drift for its followers; a follower
            // publishes its measured timeline when acquisition completes.
            if(changed || (rendering==Rendering.LOADING && pending!=null) || publicationNeeded(lastPublished,state,!held && mapped.needsState)) publish()
            party?.observe(native, rendering, mapped, sample(native, rendering, mapped))
            val p=pending
            if(rendering==Rendering.LOADING && p!=null) loading.add(p.command.id)
            if(p!=null && native.requestedUs>p.applied) {
                val done=when(val body=p.command.body) {
                    is CommandBody.Load -> if(body.start==Start.PLAYING) rendering==Rendering.PLAYING else rendering==Rendering.PAUSED
                    is CommandBody.LoadChannel -> p.channelSettled && actual.channel?.channelId==body.channel.channelId &&
                        (if(body.start==Start.PAUSED) rendering==Rendering.PAUSED else rendering==Rendering.PLAYING)
                    is CommandBody.ExitChannel -> false
                    is CommandBody.Adopt -> actual.role==Role.LEADER && rendering in setOf(Rendering.PLAYING,Rendering.PAUSED)
                    is CommandBody.Control -> when(val action=body.action) { Action.Play -> rendering==Rendering.PLAYING; Action.Pause -> rendering==Rendering.PAUSED; is Action.Seek -> {
                        val requested=action.us.toLongUs()
                        val effective=native.durationUs?.takeIf {it>0}?.let {requested.coerceAtMost(it)} ?: requested
                        p.seek?.let {it.launch==native.launch && it.generation==host.nativeGeneration && it.input==host.localMutationSequence &&
                            it.session==actual.id && it.owner==actual.ownerRev && it.item==actual.item}==true && abs(position-effective)<250_000
                    }; is Action.Next -> actual.channel!=null && actual.item.id!=action.fromItem }
                    is CommandBody.Follow -> follow(p,body,rendering,native,mapped)
                    is CommandBody.Volume -> abs(native.volume-body.ppm.toFloat()/1_000_000)<0.001f
                    else -> false
                }
                if(done) { p.follower?.let { finishFollow(p,it) } ?: run { pending=null; complete(p.command,CommandResult.Ok) } }
                else if(native.failure!=null) failPending(native.failure)
            }
        } else if(active==null && load?.isActive!=true && channelLoad==null && pending?.command?.body !is CommandBody.ExitChannel) { cancelLoads(); this.template=null; launched=null; if(state.session!=null) { state=state.copy(session=null); publish() } }
        val failure=(host.state.value as? PlaybackPlayerState.Error)?.failure?.message
        if(failure!=null) failPending(failure)
        tick(acquisition=true)
    }
    /** Everything but the session timeline is compared here. Rust judged the timeline's rate
     *  and drift in the sample's crossing (`timelineMoved`), on one clock: a published
     *  timeline that names another clock is a change by itself. */
    private fun publicationNeeded(old: DeviceState,next: DeviceState,timelineMoved: Boolean): Boolean {
        if (old.copy(session=null)!=next.copy(session=null)) return true
        val a=old.session ?: return next.session!=null
        val b=next.session ?: return true
        return a.copy(timeline=b.timeline)!=b || a.timeline.clockId!=b.timeline.clockId || timelineMoved
    }
    private fun follow(p: Pending,body: CommandBody.Follow,rendering: Rendering,native: OrdinaryPlaybackFacts,mapped: RemoteSampleEstimate): Boolean {
        val now=mapped.nowUs.toLongUs()
        val follower=p.follower ?: start(p,body,now)?.also { p.follower=it } ?: return false
        return step(follower,now,sample(native, rendering, mapped))
    }

    private fun sample(native: OrdinaryPlaybackFacts, rendering: Rendering, mapped: RemoteSampleEstimate): Sample? =
        native.positionUs?.let { position ->
            val uncertainty=listOf(mapped.uncertaintyUs.toLongUs(),native.uncertaintyUs,outputUncertaintyUs())
                .fold(0L) { sum,it -> if(it>Long.MAX_VALUE-sum) Long.MAX_VALUE else sum+it }
            Sample(mapped.requestedUs,mapped.observedUs,position.toULongUs(),rendering,
                kotlin.math.round(native.rate*1_000_000).toInt(),uncertainty.toULongUs())
        }

    /** A new acquisition for this Follow, fenced to the connection, owner and command. */
    private fun start(p: Pending,body: CommandBody.Follow,now: Long): Follower? {
        val remote=connection() ?: return null
        val owner=template?.takeIf { it.id==body.session && it.item==body.item } ?: return null
        val context=FollowContext(remote,body.session,owner.ownerRev,body.item.id,p.command.id)
        return Follower(body,FollowHandle(context,body.timeline,now.toULongUs(),lead),context,now.toULongUs())
    }
    /** One crossing: Rust advances acquisition under the follower's own fence and returns its
     *  actions and learned lead. */
    private fun step(follower: Follower,now: Long,sample: Sample?): Boolean {
        follower.steppedUs=nowUs()
        val out=follower.handle.advance(follower.at(now),sample) ?: return false
        lead=out.lead
        follower.measured=out.measured
        follower.done=out.done
        return apply(out.actions) || out.done
    }
    private fun retire(follower: Follower?) { follower?.handle?.cancel() }
    private fun finishFollow(p: Pending,follower: Follower) {
        (p.command.body as? CommandBody.Follow)?.let { follow ->
            aligned=follower
            val measured=follower.measured
            val session=state.session?.takeIf { it.id==follow.session }
            if(measured!=null && session!=null) { state=state.copy(session=session.copy(timeline=measured)); publish() }
        }
        pending=null; complete(p.command,CommandResult.Ok)
    }
    /** Executes acquisition actions through the host's ordinary entry points; true when done. */
    private fun apply(acts: List<Act>, current: () -> Boolean = { true }): Boolean {
        var done=false
        for(act in acts) {
            if (!current()) return false
            if(com.ferrex.android.BuildConfig.DEBUG) android.util.Log.d("FerrexRemote","follow_act act=$act lead=$lead local_us=${nowUs()}")
            when(act) {
                Act.Mute -> { fadeStart=null; host.setOutputGain(0f) }
                Act.Unmute -> fadeStart=nowUs()
                is Act.Seek -> host.dispatchControl(PlaybackControl.Seek(act.positionUs.toLongUs()/1000),origin=PlaybackInputOrigin.Receiver)
                Act.Play -> host.dispatchControl(PlaybackControl.SetPlaying(true),origin=PlaybackInputOrigin.Receiver)
                Act.Pause -> host.dispatchControl(PlaybackControl.SetPlaying(false),origin=PlaybackInputOrigin.Receiver)
                is Act.Rate -> host.setOrdinaryRate(act.ppm/1_000_000f)
                is Act.Pace -> host.setPace(act.ppm)
                is Act.Done -> done=true
            }
        }
        return done
    }
}

/** The acquisition fade-in length, follow.rs FADE_US: Rust emits Unmute and then Done
 *  this long apart; the host ramps its output gain over it. */
private const val FADE_US=300_000L

private fun channelFailure(value: ApiResult<*>): String = when(value) {
    is ApiResult.HttpError -> value.message
    is ApiResult.NetworkError -> value.message
    is ApiResult.ServerError -> value.message
    is ApiResult.ParseError -> value.message
    else -> "Channel playback could not be confirmed."
}

internal class RemoteSeriesContinuation(val current: () -> Boolean, val installed: (PlaybackRouteContract) -> Unit)
