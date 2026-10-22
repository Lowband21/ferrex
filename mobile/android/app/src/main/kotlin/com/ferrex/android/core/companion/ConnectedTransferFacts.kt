package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*

/** The source pause may remain unknown after this move can no longer acquire destination authority. */
internal fun TransferReceipt.controllerAuthorityRetired(): Boolean = state == TransferState.Expired &&
    !ownershipCommitted && destinationExecutionId == null && observed == null && reliable?.let {
        it.recovery == TransferRecovery.ChooseFreshPlayback && it.compensation == null &&
            it.session.ownerIncarnation == sourceIncarnation
    } == true

/** Shared factual merge only; no execution inventory, writer or authority is created. */
internal fun mergeTransferReceipt(original: SubmitTransfer, prior: TransferReceipt?, incoming: TransferReceipt): TransferReceipt {
    incoming.validateFor(original)
    if (prior == null) return incoming
    if (incoming.sequence < prior.sequence) return prior
    if (incoming.sequence == prior.sequence) {
        if (incoming != prior) throw CompanionJournalConflict()
        return prior
    }
    if (prior.controllerAuthorityRetired() && (incoming.ownershipCommitted || incoming.destinationExecutionId != null ||
        incoming.reliable?.compensation != null || incoming.state !in setOf(TransferState.Expired, TransferState.Cancelled, TransferState.Superseded)))
        throw CompanionJournalConflict()
    if (prior.destinationOperationId != incoming.destinationOperationId || prior.acceptedAt != incoming.acceptedAt || prior.expiresAt != incoming.expiresAt ||
        prior.ownershipCommitted && !incoming.ownershipCommitted ||
        prior.sourceExecutionId != null && prior.sourceExecutionId != incoming.sourceExecutionId ||
        prior.destinationExecutionId != null && prior.destinationExecutionId != incoming.destinationExecutionId ||
        prior.observed != null && prior.observed != incoming.observed ||
        prior.sourceOwnershipVerifiedAtClose && !incoming.sourceOwnershipVerifiedAtClose ||
        incoming.sourceQueueRevision < prior.sourceQueueRevision || incoming.destinationQueueRevision < prior.destinationQueueRevision)
        throw CompanionJournalConflict()
    prior.reliable?.let { previous ->
        val next = incoming.reliable ?: throw CompanionJournalConflict()
        if (next.session.id != previous.session.id || next.session.ownershipRevision < previous.session.ownershipRevision ||
            previous.destinationReady && !next.destinationReady || next.desiredState != previous.desiredState ||
            next.trackPreferences != previous.trackPreferences ||
            next.session.ownerIncarnation != previous.session.ownerIncarnation && next.session.ownershipRevision <= previous.session.ownershipRevision)
            throw CompanionJournalConflict()
        previous.compensation?.let { old ->
            val compensation = next.compensation ?: throw CompanionJournalConflict()
            if (compensation.operationId != old.operationId || compensation.executionId != old.executionId || compensation.expiresAt != old.expiresAt ||
                compensation.ownershipRevision != old.ownershipRevision || compensation.state.ordinal < old.state.ordinal) throw CompanionJournalConflict()
        }
    }
    fun proof(previous: ReplacementTargetBeforeEffect?, next: ReplacementTargetBeforeEffect?): ReplacementTargetBeforeEffect? {
        if (previous != null && next != null && previous != next) throw CompanionJournalConflict()
        return previous ?: next
    }
    val known = incoming.copy(sourceFailedBeforeEffect = proof(prior.sourceFailedBeforeEffect, incoming.sourceFailedBeforeEffect),
        targetFailedBeforeEffect = proof(prior.targetFailedBeforeEffect, incoming.targetFailedBeforeEffect))
    known.validateFor(original)
    return known
}
