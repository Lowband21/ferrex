package com.ferrex.android.core.remote

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.util.UUID

internal data class IntentView(val id: Id, val intent: Intent, val status: Status, val session: Id? = null)
/** Live-process waits use original monotonic submission time across reconnect and Welcome. */
internal class IntentSender(private val now: () -> Long, private val send: (ClientFrame) -> Boolean,
    private val consumed: (Id, IntentOutcome, Id?) -> Unit) {
    private data class Wait(val id: Id, var intent: Intent, val submitted: Long, var sent: Long=Long.MIN_VALUE,
        var loading: Boolean=false)
    private val waits = linkedMapOf<Id,Wait>()
    private val _view = MutableStateFlow<IntentView?>(null)
    val view = _view.asStateFlow()
    private val _followed = MutableStateFlow<Id?>(null)
    val followedState = _followed.asStateFlow()
    var followed: Id?
        get() = _followed.value
        set(value) { _followed.value = value }
    fun submit(intent: Intent): Id? {
        if (waits.size>=64) return null
        if(intent is Intent.Play) followed=null
        if(intent is Intent.Move) followed=intent.value.session
        val id=Id(UUID.randomUUID().toString()); val wait=Wait(id,intent,now()); waits[id]=wait
        _view.value=IntentView(id,intent,Status.Accepted); tick(null); return id
    }
    fun confirm() {
        val displayed=_view.value ?: return
        val wait=waits[displayed.id] ?: return
        wait.intent=when(val i=wait.intent) { is Intent.Play -> i.copy(value=i.value.copy(replace=true)); is Intent.Move -> i.copy(value=i.value.copy(replace=true)); else -> return }
        wait.sent=Long.MIN_VALUE
        _view.value=IntentView(wait.id,wait.intent,Status.Accepted)
        if(!expired(wait) && send(ClientFrame.Intent(IntentPayload(wait.id,wait.intent)))) wait.sent=now()
    }
    fun cancel() { _view.value?.id?.let { waits[it] }?.let { finish(it,Status.Failed(Failed(FailedReason.Superseded))) } }
    fun status(id: Id, status: Status, session: Id? = null) {
        val wait=waits[id] ?: return // A late frame cannot revise a consumed terminal.
        if (expired(wait)) { finish(wait,Status.Failed(Failed(FailedReason.Timeout))); return }
        if (status==Status.Done || status is Status.Failed) finish(wait,status,session) else if(_view.value?.id==id) _view.value=IntentView(id,wait.intent,status)
    }
    private fun finish(wait: Wait,status: Status,session: Id? = null) {
        waits.remove(wait.id)
        val outcome=if(status==Status.Done) IntentOutcome.Done else IntentOutcome.Failed((status as Status.Failed).value)
        val assigned=if(status==Status.Done) session else null
        consumed(wait.id,outcome,assigned)
        if (_view.value?.id==wait.id) _view.value=IntentView(wait.id,wait.intent,status,assigned)
        // Following changes with the submitted interaction, never an older terminal callback.
    }
    private fun expired(w: Wait): Boolean = now()-w.submitted>=when {
        w.intent is Intent.Control || w.intent is Intent.Volume -> 5_000L
        w.loading -> 45_000L
        else -> 20_000L
    }
    fun tick(roster: RosterPayload?) {
        for(w in waits.values.toList()) {
            val target=when(val i=w.intent) { is Intent.Play -> i.value.to; is Intent.Move -> i.value.to; else -> null }
            val loading=roster?.devices?.firstOrNull { it.key==target }?.state?.session
            if (!expired(w) && loading?.rendering==Rendering.Loading && when(val i=w.intent) {
                is Intent.Play -> loading.item==i.value.item
                is Intent.Move -> loading.id==i.value.session
                else -> false
            }) w.loading=true
            if (expired(w)) { finish(w,Status.Failed(Failed(FailedReason.Timeout))); continue }
            val now=now()
            if(now-w.submitted<10_000 && (w.sent==Long.MIN_VALUE || now-w.sent>=1000) && send(ClientFrame.Intent(IntentPayload(w.id,w.intent)))) w.sent=now
        }
    }
    fun reconnect() {
        waits.values.forEach { it.sent=Long.MIN_VALUE }
        // Welcome discards remote-derived Accepted/Confirm presentation, not the local wait/receipt.
        _view.value?.let { view -> if(waits.containsKey(view.id)) _view.value=view.copy(status=Status.Accepted) }
    }
    fun clear() { waits.clear(); _view.value=null; followed=null }
}
