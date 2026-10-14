package com.ferrex.android.ui.auth.tv

import com.ferrex.android.core.auth.tv.*
import org.junit.Assert.*
import org.junit.Test

class TvSignInPresentationTest {
    private fun status(state: TvState) = TvStatus("20314253-6475-7687-98a9-bacbdcedfe0f",state,"1","2026-10-14T02:00:00Z",null,5)
    @Test fun uncertainDeliveryCannotOfferNewChallengeOrAbandonBeforeIssuanceIsKnown() {
        val unknown=TvSignInState(TvSignInStage.DeliveryUnknown,status=status(TvState.Approved),failure=TvFailure.Network)
        assertEquals(listOf(TvSignInAction.CheckStatus),tvSignInPresentation(unknown).actions.map { it.action })
        val issued=tvSignInPresentation(unknown.copy(status=status(TvState.Issued)))
        assertEquals(listOf(TvSignInAction.Abandon,TvSignInAction.CheckStatus),issued.actions.map { it.action })
        assertFalse(issued.showCode)
        assertFalse(tvSignInPresentation(TvSignInState(TvSignInStage.CancelUnknown,status=status(TvState.Pending))).actions.any { it.action==TvSignInAction.Start || it.action==TvSignInAction.UsePassword })
    }
    @Test fun codeAndQrAreOnlyOfferedForKnownCurrentPendingRequests() {
        val pending=TvSignInState(TvSignInStage.Waiting,code="0123ABCD",status=status(TvState.Pending))
        assertTrue(tvSignInPresentation(pending).showCode)
        assertFalse(tvSignInPresentation(pending.copy(failure=TvFailure.Network)).showCode)
        assertFalse(tvSignInPresentation(pending.copy(code=null)).showCode)
        assertFalse(tvSignInPresentation(pending.copy(code="IIIIIIII")).showCode)
        assertFalse(tvSignInPresentation(pending.copy(stage=TvSignInStage.Redeeming,status=status(TvState.Approved))).showCode)
        assertFalse(tvSignInPresentation(pending.copy(stage=TvSignInStage.Expired)).showCode)
    }
}
