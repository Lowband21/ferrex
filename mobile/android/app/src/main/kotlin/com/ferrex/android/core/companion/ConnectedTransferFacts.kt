package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*

/** Shared factual merge only; no execution inventory, writer or authority is created. */
internal fun mergeTransferReceipt(original: SubmitTransfer, prior: TransferReceipt?, incoming: TransferReceipt): TransferReceipt {
    incoming.validateFor(original)
    if (prior == null) return incoming
    if (incoming.sequence < prior.sequence) return prior
    if (incoming.sequence == prior.sequence) {
        if (incoming != prior) throw CompanionJournalConflict()
        return prior
    }
    if (prior.destinationOperationId != incoming.destinationOperationId || prior.acceptedAt != incoming.acceptedAt || prior.expiresAt != incoming.expiresAt ||
        prior.ownershipCommitted && !incoming.ownershipCommitted ||
        prior.sourceExecutionId != null && prior.sourceExecutionId != incoming.sourceExecutionId ||
        prior.destinationExecutionId != null && prior.destinationExecutionId != incoming.destinationExecutionId ||
        prior.observed != null && prior.observed != incoming.observed ||
        prior.sourceOwnershipVerifiedAtClose && !incoming.sourceOwnershipVerifiedAtClose ||
        incoming.sourceQueueRevision < prior.sourceQueueRevision || incoming.destinationQueueRevision < prior.destinationQueueRevision)
        throw CompanionJournalConflict()
    fun proof(previous: ReplacementTargetBeforeEffect?, next: ReplacementTargetBeforeEffect?): ReplacementTargetBeforeEffect? {
        if (previous != null && next != null && previous != next) throw CompanionJournalConflict()
        return previous ?: next
    }
    val known = incoming.copy(sourceFailedBeforeEffect = proof(prior.sourceFailedBeforeEffect, incoming.sourceFailedBeforeEffect),
        targetFailedBeforeEffect = proof(prior.targetFailedBeforeEffect, incoming.targetFailedBeforeEffect))
    known.validateFor(original)
    return known
}
