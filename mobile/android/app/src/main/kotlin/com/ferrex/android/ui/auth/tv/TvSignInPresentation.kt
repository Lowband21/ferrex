package com.ferrex.android.ui.auth.tv

import com.ferrex.android.core.auth.tv.*

enum class TvSignInAction { Start, RetryCreate, CheckStatus, RetryAdmission, Cancel, Abandon, UsePassword, Back }
data class TvSignInActionLabel(val action: TvSignInAction, val label: String)
data class TvSignInPresentation(
    val title: String, val body: String, val actions: List<TvSignInActionLabel>, val showCode: Boolean = false,
)

/** Recovery actions reflect known server state; a network failure never proves issuance or cancellation. */
fun tvSignInPresentation(state: TvSignInState): TvSignInPresentation {
    fun action(action: TvSignInAction, label: String) = TvSignInActionLabel(action, label)
    val start = action(TvSignInAction.Start, "Get a new code")
    val password = action(TvSignInAction.UsePassword, "Use username and password")
    val check = action(TvSignInAction.CheckStatus, "Check again")
    return when (state.stage) {
        TvSignInStage.Idle -> TvSignInPresentation("Sign in with your phone", "Approve this TV from your account in Ferrex.", listOf(action(TvSignInAction.Start, "Get a code"), password))
        TvSignInStage.Creating -> TvSignInPresentation("Getting your sign-in code", "Keep Ferrex open while the server prepares your request.", emptyList())
        TvSignInStage.CreateUnknown -> TvSignInPresentation("Checking your sign-in request", "The request may have reached the server. Check it before starting again.", listOf(action(TvSignInAction.RetryCreate, "Check request")))
        TvSignInStage.Waiting -> if (state.failure == null && state.status?.state == TvState.Pending && normalizeTvCode(state.code.orEmpty()) == state.code && state.code != null)
            TvSignInPresentation("Sign in with your phone", "Waiting for phone approval", listOf(password, action(TvSignInAction.Cancel, "Cancel")), showCode = true)
        else TvSignInPresentation("Waiting for the server", "Your code may still be active. Reconnect to check its status.", listOf(action(TvSignInAction.CheckStatus, "Check connection"), password))
        TvSignInStage.Approved, TvSignInStage.Redeeming, TvSignInStage.Admitting -> TvSignInPresentation("Finishing sign-in", "Your phone approved this TV. Keep Ferrex open while it finishes.", emptyList())
        TvSignInStage.DeliveryUnknown -> if (state.status?.state == TvState.Issued)
            TvSignInPresentation("Sign-in didn’t finish", "The server signed this TV in, but the sign-in details didn’t arrive. End that sign-in before getting a new code.", listOf(action(TvSignInAction.Abandon, "End sign-in and start again"), check))
        else TvSignInPresentation("Checking sign-in", "The sign-in response didn’t arrive. Check what happened before trying again.", listOf(check))
        TvSignInStage.AdmissionRequired -> TvSignInPresentation("Sign-in didn’t finish", "The sign-in details arrived, but could not be saved or checked. Retry finishing sign-in.", listOf(action(TvSignInAction.RetryAdmission, "Finish sign-in"), action(TvSignInAction.Abandon, "End sign-in and start again")))
        TvSignInStage.Cancelling -> TvSignInPresentation("Cancelling sign-in", "Keep Ferrex open while the request is cancelled.", emptyList())
        TvSignInStage.CancelUnknown -> TvSignInPresentation("Checking cancellation", "Cancellation may have reached the server. Check before leaving sign-in.", listOf(check, action(TvSignInAction.Cancel, "Retry cancellation")))
        TvSignInStage.Abandoning -> TvSignInPresentation("Ending sign-in", "Keep Ferrex open while the unfinished sign-in is ended.", emptyList())
        TvSignInStage.AbandonUnknown -> TvSignInPresentation("Checking sign-in ended", "The response didn’t arrive. Check before getting a new code.", listOf(check, action(TvSignInAction.Abandon, "Retry ending sign-in")))
        TvSignInStage.SignedIn -> TvSignInPresentation("Signed in", "Opening Ferrex…", emptyList())
        TvSignInStage.Expired -> TvSignInPresentation("This code has expired", "Get a new code, then approve this TV on your phone.", listOf(start, password))
        TvSignInStage.Terminal -> when (state.status?.state) {
            TvState.Denied -> TvSignInPresentation("Sign-in wasn’t approved", "Start again if you rejected the request by mistake.", listOf(start, password))
            TvState.Expired -> TvSignInPresentation("This code has expired", "Get a new code, then approve this TV on your phone.", listOf(start, password))
            TvState.Abandoned -> TvSignInPresentation("Sign-in ended", "Get a new code to sign in with your phone.", listOf(start, password))
            TvState.Cancelled -> TvSignInPresentation("Sign-in cancelled", "Get a new code to sign in with your phone.", listOf(start, password))
            else -> TvSignInPresentation("Sign-in is no longer available", "Start a new request or use your account credentials.", listOf(start, password))
        }
        TvSignInStage.Unavailable -> TvSignInPresentation("Phone sign-in unavailable", "This request could not be started on the selected server.", listOf(action(TvSignInAction.Start, "Try again"), password))
    }
}
