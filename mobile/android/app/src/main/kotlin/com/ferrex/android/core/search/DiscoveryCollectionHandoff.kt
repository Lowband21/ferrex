package com.ferrex.android.core.search

import com.ferrex.android.core.collections.*

/** Desktop defaults: named new live collection, manual refresh, one-day interval, explicit Pins. */
internal fun DiscoveryReviewState.collectionCapture(binding: CollectionAuthoringBinding): CollectionProposalSaveCapture? {
    val reviewed = saveReview() ?: return null
    val title = record?.saveTitle?.trim() ?: return null
    if (collectionTitleError(title) != null || !proposalAuthorityMatches(reviewed.canonicalAuthority, binding)) return null
    fun List<SearchMediaId>.collectionIds() = map { CollectionMediaId(it.type.routeSegment, it.id) }
    return CollectionProposalSaveCapture(binding, visitId, reviewed.canonicalAuthority, reviewed.proposalId, reviewed.proposalRevision,
        reviewed.evidenceRevision, reviewed.reviewedMediaIds.collectionIds(), reviewed.canonicalRule, title,
        refreshIntervalMinutes = 1440, automatic = false, pinnedMediaIds = reviewed.pinnedMediaIds.collectionIds(),
        excludedMediaIds = reviewed.excludedMediaIds.collectionIds())
}

/** Completion survives loss of the originating visit. It must never become another creation. */
internal fun DiscoveryReviewState.completedCollectionResult(actor: CollectionAuthoringState, binding: CollectionAuthoringBinding): CollectionProposalSaveResult? {
    val operation = record?.current ?: return null
    val result = actor.lastProposalResult ?: return null
    val receipt = result.receipt
    if (pending || actor.busy || actor.pending != null || actor.storageBlocked || !proposalAuthorityMatches(operation.canonicalAuthority, binding) ||
        actor.binding != binding || result.binding != binding || actor.generation != result.generation ||
        receipt.authority != operation.canonicalAuthority || receipt.rule != operation.canonicalRule ||
        receipt.proposal_id != operation.record.proposalId || receipt.proposal_revision != operation.proposalRevision ||
        receipt.members != reviewedIds.map { CollectionMediaId(it.type.routeSegment, it.id) } ||
        receipt.excluded != record.excluded.map { CollectionMediaId(it.type.routeSegment, it.id) }) return null
    return result
}

internal fun DiscoveryReviewState.canSubmitCollection(actor: CollectionAuthoringState, binding: CollectionAuthoringBinding): Boolean =
    collectionCapture(binding) != null && actor.binding == binding && !actor.busy && !actor.storageBlocked && actor.pending == null &&
        actor.draft == null && !actor.draftNeedsReload && completedCollectionResult(actor, binding) == null

/** Only explicit Check captures this original command. It is memory-only and owns no write. */
internal data class DiscoveryCollectionRecoveryCheck(
    val command: CollectionAuthoringCommand,
    val binding: CollectionAuthoringBinding,
    val generation: Long,
    val reviewVisitId: String,
) {
    fun confirmed(actor: CollectionAuthoringState): DiscoveryCollectionRecoveryOutcome? = runCatching {
        if (actor.binding != binding || actor.generation != generation || actor.busy || actor.storageBlocked || actor.pending != null) return null
        val result = actor.lastProposalResult ?: return null
        if (result.binding != binding || result.generation != generation || result.receipt.request_id != command.operation) return null
        command.validate(); command.proposalRequest.validateBinding(binding); command.proposalRequest.validateReceipt(result.receipt)
        DiscoveryCollectionRecoveryOutcome(binding, generation, reviewVisitId, result.receipt, command)
    }.getOrNull()
}

/** A fresh, deliberate recovery visit; never persisted or reconstructed as the original caller. */
internal data class DiscoveryCollectionRecoveryOutcome(
    val binding: CollectionAuthoringBinding,
    val generation: Long,
    val reviewVisitId: String,
    val receipt: CollectionProposalCreationReceipt,
    val originalCommand: CollectionAuthoringCommand? = null,
) {
    init { originalCommand?.let { it.validate(); it.proposalRequest.validateBinding(binding); it.proposalRequest.validateReceipt(receipt) } }
}

internal fun DiscoveryReviewState.prepareCollectionRecoveryCheck(actor: CollectionAuthoringState, binding: CollectionAuthoringBinding): DiscoveryCollectionRecoveryCheck? = runCatching {
    if (actor.binding != binding || actor.busy || actor.storageBlocked) return null
    val command = actor.pending?.command?.takeIf { it.protocol == CollectionAuthoringProtocol.ProposalCreation } ?: return null
    command.validate(); command.proposalRequest.validateBinding(binding)
    DiscoveryCollectionRecoveryCheck(command.copy(), binding, actor.generation, visitId)
}.getOrNull()

/** P3 also validates already-resolved journal receipts against their original command on reopen.
 * Explicit acknowledgement creates a new current return handle, without reading or replaying a write.
 */
internal fun DiscoveryReviewState.acknowledgeCompletedCollection(actor: CollectionAuthoringState, binding: CollectionAuthoringBinding): DiscoveryCollectionRecoveryOutcome? {
    val completed = completedCollectionResult(actor, binding) ?: return null
    return DiscoveryCollectionRecoveryOutcome(binding, actor.generation, visitId, completed.receipt)
}

/** A null old visit alone cannot open. An explicit, exact recovery handoff can own a new return. */
internal fun DiscoveryReviewState.acceptedCollectionResult(actor: CollectionAuthoringState, binding: CollectionAuthoringBinding): CollectionProposalSaveResult? {
    val completed = completedCollectionResult(actor, binding) ?: return null
    if (completed.reviewVisitId == visitId) return completed
    val recovery = collectionRecovery ?: return null
    if (recovery.binding != binding || recovery.generation != actor.generation || recovery.reviewVisitId != visitId || recovery.receipt != completed.receipt) return null
    return completed
}

internal fun DiscoveryReviewState.completedCollectionTitle(result: CollectionProposalSaveResult): String =
    collectionRecovery?.takeIf { it.receipt == result.receipt && it.reviewVisitId == visitId }?.originalCommand?.proposalRequest?.title
        ?: if (result.reviewVisitId == visitId) record?.saveTitle?.trim() ?: "Saved collection" else "Saved collection"
