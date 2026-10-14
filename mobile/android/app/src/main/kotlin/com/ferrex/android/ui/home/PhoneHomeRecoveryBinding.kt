package com.ferrex.android.ui.home

import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import com.ferrex.android.core.home.*

internal data class PhoneHomeRecoveryBinding(val operation: String, val canRecover: Boolean, val busy: Boolean,
    val message: String, val onRecover: () -> Unit)

/** The displayed pending operation reaches the original Home actor; no new mutation is minted. */
internal fun phoneHomeRecoveryBinding(rendered: HomeState, currentState: () -> HomeState?, visitCurrent: () -> Boolean,
    busy: Boolean, recover: (String) -> Unit): PhoneHomeRecoveryBinding? {
    val pending = rendered.recovery ?: return null
    fun current() = visitCurrent() && currentState()?.recovery?.operation == pending.operation
    return PhoneHomeRecoveryBinding(pending.operation, !busy && current(), busy,
        if (pending.resolved) "Home change saved; recovery cleanup remains" else "Home change result unknown",
        { if (!busy && current()) recover(pending.operation) })
}

@Composable
internal fun PhoneHomeRecoveryContext(recovery: PhoneHomeRecoveryBinding?) {
    if (recovery != null) {
        Text(recovery.message)
        TextButton(enabled = recovery.canRecover, onClick = recovery.onRecover) {
            Text(if (recovery.busy) "Recovering…" else "Retry Home change")
        }
    }
}
