package com.ferrex.android.core.watch

import com.ferrex.android.core.companion.wire.MediaId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.util.UUID

@Serializable
sealed class BulkWatchScope {
    @Serializable @SerialName("series") data class Series(val id: String) : BulkWatchScope()
    @Serializable @SerialName("season") data class Season(val id: String) : BulkWatchScope()
    @Serializable @SerialName("items") data class Items(val ids: List<MediaId>) : BulkWatchScope()
}
@Serializable data class BulkWatchPreviewRequest(val version: Int = 1, val watched: Boolean, val scope: BulkWatchScope)
@Serializable data class BulkWatchRequest(val version: Int = 1, @SerialName("command_id") val commandId: String,
    val watched: Boolean, val scope: BulkWatchScope, @SerialName("expected_resolved") val expectedResolved: Int)
@Serializable data class BulkWatchReceipt(val resolved: Int, val changed: Int, val unchanged: Int,
    @SerialName("ordinary_watch_revision") val ordinaryWatchRevision: Long) {
    fun valid() = resolved > 0 && changed >= 0 && unchanged >= 0 && changed + unchanged == resolved && ordinaryWatchRevision >= 0
}
data class BulkWatchState(val phase: Phase = Phase.Idle, val preview: BulkWatchPreviewRequest? = null,
    val receipt: BulkWatchReceipt? = null, val command: BulkWatchRequest? = null, val message: String? = null) {
    enum class Phase { Idle, Resolving, Confirm, Sending, Retryable, Unknown, Result, Error }
    val busy get() = phase == Phase.Resolving || phase == Phase.Sending
}

/** A captured watch transport on one account/server. Credentials are frozen by
 * the existing identified-watch executor, never read from a later login. */
internal data class BulkWatchSession(val ownerKey: String, val current: () -> Boolean,
    val preview: suspend (BulkWatchPreviewRequest) -> GlobalWatchReply<BulkWatchReceipt>,
    val command: suspend (BulkWatchRequest,String) -> GlobalWatchReply<BulkWatchReceipt>,
    val supportsFresh: () -> Boolean = { true })

/** Capability facts authorize fresh work only for their exact current content binding. */
internal fun bulkWatchSupported(binding: GlobalWatchBinding?, actual: com.ferrex.android.core.channels.ChannelFeatureState?): Boolean {
    val feature = actual ?: return false
    val current = feature.binding ?: return false
    val capability = feature.capabilities?.personal_channels ?: return false
    return binding != null && current.route == binding.route && current.policyRevision == binding.policyRevision &&
        current.corpusRevision == binding.corpusRevision && capability.version == 1 && capability.bulk_watch_commands
}

/** One authenticated repository owns confirmation and exact-body retry. */
internal class BulkWatchController(private var capture: () -> BulkWatchSession? = { null }, private val committed: () -> Unit) {
    private val _state=MutableStateFlow(BulkWatchState())
    val state=_state.asStateFlow()
    val freshAvailable get() = capture()?.let { it.current() && it.supportsFresh() } == true
    private var generation=0L
    private var session:BulkWatchSession?=null
    private var body:String?=null
    fun install(capture: () -> BulkWatchSession?) { this.capture=capture }
    fun invalidate() {generation++;session=null;body=null;_state.value=BulkWatchState()}
    fun dismiss() {if(!_state.value.busy && _state.value.phase!=BulkWatchState.Phase.Unknown) {session=null;body=null;_state.value=BulkWatchState()}}
    suspend fun request(scope:BulkWatchScope,watched:Boolean,stillCurrent:()->Boolean={true}) {
        if(_state.value.busy || _state.value.phase==BulkWatchState.Phase.Unknown || !stillCurrent()) return
        val captured=capture()?.takeIf {it.current()}
        if(captured==null) {_state.value=BulkWatchState(BulkWatchState.Phase.Error,message="Watch access is unavailable. Reconnect and try again.");return}
        if (!captured.supportsFresh()) {_state.value=BulkWatchState(BulkWatchState.Phase.Error,message="Bulk watch actions aren’t available on this server.");return}
        session=captured
        val expected=++generation
        val preview=BulkWatchPreviewRequest(watched=watched,scope=scope)
        _state.value=BulkWatchState(BulkWatchState.Phase.Resolving,preview)
        val result=try { captured.preview(preview) } catch (cancelled: CancellationException) {
            if(generation==expected) _state.value=BulkWatchState()
            throw cancelled
        }
        if(generation!=expected) return
        if(!stillCurrent() || !captured.current()) {_state.value=BulkWatchState(BulkWatchState.Phase.Error,message="Watch access changed. Reload and try again.");return}
        _state.value=when(result) {
            is GlobalWatchReply.Success -> if(result.value.valid()) BulkWatchState(BulkWatchState.Phase.Confirm,preview,result.value)
                else BulkWatchState(BulkWatchState.Phase.Error,message="The server returned invalid watch counts. Reload and try again.")
            is GlobalWatchReply.Failure -> BulkWatchState(BulkWatchState.Phase.Error,message=result.message)
        }
    }
    suspend fun confirm(stillCurrent:()->Boolean={true}) {
        val shown=_state.value
        if(shown.phase!=BulkWatchState.Phase.Confirm || !stillCurrent()) return
        if (session?.supportsFresh?.invoke() != true) {_state.value=BulkWatchState(BulkWatchState.Phase.Error,message="Bulk watch actions aren’t available on this server.");return}
        val preview=shown.preview?:return
        val command=BulkWatchRequest(commandId=UUID.randomUUID().toString(),watched=preview.watched,scope=preview.scope,expectedResolved=shown.receipt?.resolved?:return)
        body=globalWatchJson.encodeToString(BulkWatchRequest.serializer(),command)
        send(command,stillCurrent,false)
    }
    suspend fun retry(stillCurrent:()->Boolean={true}) {
        val shown=_state.value
        if(shown.phase !in setOf(BulkWatchState.Phase.Unknown,BulkWatchState.Phase.Retryable) || !stillCurrent()) return
        shown.command?.let {send(it,stillCurrent,shown.phase==BulkWatchState.Phase.Unknown)}
    }
    private suspend fun send(command:BulkWatchRequest,stillCurrent:()->Boolean,wasUnknown:Boolean) {
        val expected=generation
        val originalBody=body?:return
        val captured=session?.takeIf {it.current()} ?: capture()?.takeIf {it.current() && it.ownerKey==session?.ownerKey}
        if(captured==null) {_state.value=BulkWatchState(if(wasUnknown) BulkWatchState.Phase.Unknown else BulkWatchState.Phase.Error,command=command,message="Watch access changed. Reconnect to this account to retry.");return}
        session=captured
        _state.value=BulkWatchState(BulkWatchState.Phase.Sending,command=command)
        val result=try { captured.command(command,originalBody) } catch (cancelled: CancellationException) {
            if(generation==expected) _state.value=BulkWatchState(BulkWatchState.Phase.Unknown,command=command,
                message="Watch update unconfirmed. Reconnect and retry this action.")
            throw cancelled
        }
        if(generation!=expected) return
        if(!stillCurrent() || !captured.current()) {_state.value=BulkWatchState(BulkWatchState.Phase.Unknown,command=command,message="Watch update unconfirmed. Reconnect and retry this action.");return}
        _state.value=when(result) {
            is GlobalWatchReply.Success -> if(result.value.valid() && result.value.resolved==command.expectedResolved) {
                committed();BulkWatchState(BulkWatchState.Phase.Result,receipt=result.value,command=command)
            } else BulkWatchState(BulkWatchState.Phase.Unknown,command=command,message="Could not confirm the watch response. Retry this action.")
            is GlobalWatchReply.Failure -> {
                val rolledBack=!wasUnknown && result.delivery==GlobalWatchDelivery.Rejected && result.code=="watch_retry"
                val rejected=!wasUnknown && result.delivery in setOf(GlobalWatchDelivery.Rejected,GlobalWatchDelivery.NotDispatched) && result.code!="watch_retry"
                BulkWatchState(if(rolledBack) BulkWatchState.Phase.Retryable else if(rejected) BulkWatchState.Phase.Error else BulkWatchState.Phase.Unknown,command=command.takeUnless {rejected},message=when(result.code) {
                    "watch_bulk_scope_changed"->"Available episodes changed. Close this message and confirm the new count."
                    "watch_retry"->"Watch state is busy. Retry the same action."
                    else->result.message
                })
            }
        }
    }
}
