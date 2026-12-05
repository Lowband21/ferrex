package com.ferrex.android.core.remote

import com.ferrex.remote.core.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.UUID

internal data class IntentView(val id: Uuid, val intent: Intent, val status: Status)
/** Live-process waits use original monotonic submission time across reconnect and Welcome.
 *  Rust's IntentWaitHandle owns each deadline (and its Loading cap) and writes the consumed
 *  receipt; this keeps the visible operation, resends and Confirm. Times are microseconds. */
internal class IntentSender(private val now: () -> Long, private val send: (ClientFrame) -> Boolean,
    /** The current connection's fence and this device's key; null before a connection. */
    private val authority: () -> Pair<RemoteContext, DeviceKey>?,
    /** The device state a consumed receipt is written into. */
    private val device: () -> DeviceState,
    private val consumed: (Uuid, IntentOutcome, DeviceState) -> Unit) {
    private class Wait(val key: IntentKey, var intent: Intent, val submitted: Long, var context: RemoteContext,
        var handle: IntentWaitHandle, var deadline: Long, var sent: Long=Long.MIN_VALUE,
        /** When the target first reported Loading for this wait (it moved the deadline to the cap). */
        var loadingAt: Long?=null)
    private val waits = linkedMapOf<Uuid,Wait>()
    private val _view = MutableStateFlow<IntentView?>(null)
    val view = _view.asStateFlow()
    private val _followed = MutableStateFlow<SessionId?>(null)
    val followedState = _followed.asStateFlow()
    var followed: SessionId?
        get() = _followed.value
        set(value) { _followed.value = value }
    private fun Wait.rearm() { deadline = handle.deadlineUs(context)?.toLongUs() ?: deadline }
    fun submit(intent: Intent): Uuid? {
        val (context, controller) = authority() ?: return null
        if (waits.size>=64) return null
        if(intent is Intent.Play && intent.mode==Mode.NOW) followed=null
        if(intent is Intent.Move) followed=intent.session
        val submitted=now(); val key=IntentKey(controller, UUID.randomUUID().toString())
        val wait=Wait(key,intent,submitted,context,IntentWaitHandle(context,key,intent,submitted.toULongUs()),Long.MAX_VALUE).apply { rearm() }
        waits[key.id]=wait
        _view.value=IntentView(key.id,intent,Status.Accepted); tick(null); return key.id
    }
    private fun dispatch(wait: Wait): Boolean = wait.handle.frame(wait.context)?.let(send) == true
    fun confirm() {
        val displayed=_view.value ?: return
        val wait=waits[displayed.id] ?: return
        wait.intent=when(val i=wait.intent) { is Intent.Play -> i.copy(replace=true); is Intent.Move -> i.copy(replace=true); else -> return }
        // The same operation and original deadline, now carrying the replacement answer. Loading
        // replays at the instant it arrived: Rust ignores one at or after the submission bound.
        wait.handle=IntentWaitHandle(wait.context,wait.key,wait.intent,wait.submitted.toULongUs())
        wait.loadingAt?.let { wait.handle.loading(wait.context,wait.key,it.toULongUs()) }
        wait.rearm()
        wait.sent=Long.MIN_VALUE
        _view.value=IntentView(wait.key.id,wait.intent,Status.Accepted)
        if(!expired(wait) && dispatch(wait)) wait.sent=now()
    }
    fun cancel() { _view.value?.id?.let { waits[it] }?.let { finish(it,Status.Failed(FailedReason.Superseded)) } }
    fun status(id: Uuid, status: Status) {
        val wait=waits[id] ?: return // A late frame cannot revise a consumed terminal.
        if (status==Status.Done || status is Status.Failed || expired(wait)) finish(wait,status)
        else if(_view.value?.id==id) _view.value=IntentView(id,wait.intent,status)
    }
    /** Rust decides the outcome (a deadline keeps a delivered failure's reason). */
    private fun finish(wait: Wait,status: Status?) {
        val consumption=wait.handle.consume(wait.context,wait.key,device(),now().toULongUs(),status)
        val outcome=consumption.outcome ?: return
        waits.remove(wait.key.id)
        consumed(wait.key.id,outcome,consumption.state)
        if (_view.value?.id==wait.key.id) _view.value=IntentView(wait.key.id,wait.intent,outcome.status())
        // Following changes with the submitted interaction, never an older terminal callback.
    }
    private fun expired(w: Wait): Boolean = now()>=w.deadline
    fun tick(roster: RosterSnapshot?) {
        for(w in waits.values.toList()) {
            val target=when(val i=w.intent) { is Intent.Play -> i.to; is Intent.Move -> i.to; else -> null }
            val loading=roster?.devices?.firstOrNull { it.key==target }?.state?.session
            if (w.loadingAt==null && !expired(w) && loading?.rendering==Rendering.LOADING && when(val i=w.intent) {
                is Intent.Play -> loading.item==i.item
                is Intent.Move -> loading.id==i.session
                else -> false
            }) { val at=now(); w.loadingAt=at; w.handle.loading(w.context,w.key,at.toULongUs()); w.rearm() }
            if (expired(w)) { finish(w,null); continue }
            val now=now()
            if(now-w.submitted<10_000_000 && (w.sent==Long.MIN_VALUE || now-w.sent>=1_000_000) && dispatch(w)) w.sent=now
        }
    }
    /** A new socket for the same authority keeps every operation and its deadline. */
    fun reconnect(context: RemoteContext) {
        waits.values.forEach { if(it.handle.reconnect(context)) it.context=context; it.sent=Long.MIN_VALUE }
        // Welcome discards remote-derived Accepted/Confirm presentation, not the local wait/receipt.
        _view.value?.let { view -> if(waits.containsKey(view.id)) _view.value=view.copy(status=Status.Accepted) }
    }
    fun clear() { waits.clear(); _view.value=null; followed=null }
}
