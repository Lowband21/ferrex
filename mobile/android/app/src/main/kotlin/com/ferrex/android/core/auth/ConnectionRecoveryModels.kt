package com.ferrex.android.core.auth

import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState

/** What an authenticated surface shows of the connection lifecycle's view (D6): its copy and gates. */
data class AuthenticatedConnectionUi(
    /** Verified and current. */
    val online: Boolean,
    /** A check is in flight. */
    val checking: Boolean,
    val visible: Boolean,
    val title: String,
    val message: String,
    val retryLabel: String,
    val retryEnabled: Boolean,
    val networkActionsEnabled: Boolean,
    val networkActionMessage: String?,
)

/** The lifecycle's status copy, Retry and network-action gate, for a surface that keeps cached UI mounted. */
fun SignedInSession.connectionRecoveryUi(): AuthenticatedConnectionUi {
    val retry = view.actions.firstOrNull { it.kind == ConnectionActionKind.RETRY }
    val state = view.state
    return AuthenticatedConnectionUi(
        online = state is ConnectionState.Ready,
        checking = state is ConnectionState.Unavailable && state.checking,
        visible = state !is ConnectionState.Ready,
        title = view.status.short,
        message = view.status.detail,
        retryLabel = (retry?.availability as? Availability.Disabled)?.reason?.en ?: retry?.label?.en ?: "Retry",
        retryEnabled = retry?.availability == Availability.Enabled,
        networkActionsEnabled = view.networkActions,
        networkActionMessage = view.networkMessage?.en,
    )
}
