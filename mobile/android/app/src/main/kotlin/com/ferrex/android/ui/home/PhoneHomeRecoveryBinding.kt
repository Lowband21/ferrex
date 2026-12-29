package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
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
        if (recovery.busy) FerrexFeedback("Recovering…", kind = FeedbackKind.Progress)
        // The journal can be left over from a previous session, even after
        // a successful save. Keep recovery available without taking focus.
        else FerrexFeedback(recovery.message, kind = FeedbackKind.WarningToast, subject = recovery.operation,
            action = FerrexStatusAction("Retry Home change", enabled = recovery.canRecover, onClick = recovery.onRecover))
    }
}
