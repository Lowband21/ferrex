@file:OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)

package com.ferrex.android.core.search

import com.ferrex.connectivity.BuilderProgress
import kotlinx.serialization.Serializable
import kotlinx.serialization.EncodeDefault
import kotlinx.serialization.json.*
import java.security.MessageDigest

internal enum class DiscoveryReviewPhase { Restoring, Ready, Running, Unknown, Failed, Retired, Blocked }
@Serializable internal enum class DiscoveryDraftScope { Remaining, Selection }
@Serializable internal data class DiscoveryReviewCheckpoint(
    val operation: DiscoveryOperation,
    val selected: List<SearchMediaId>,
    val kept: List<SearchMediaId>,
    val excluded: List<SearchMediaId>,
    @EncodeDefault(EncodeDefault.Mode.NEVER) val additions: List<DiscoveryConsideredCandidate> = emptyList(),
)
@Serializable internal data class DiscoveryRefinementDraft(
    val proposalId: String,
    val proposalRevision: String,
    val target: DiscoveryRefinementTarget,
    val instruction: String = "",
    val scope: DiscoveryDraftScope = DiscoveryDraftScope.Remaining,
    val reviewing: Boolean = false,
) {
    val isFollowUp get() = target == DiscoveryRefinementTarget.Results && scope == DiscoveryDraftScope.Remaining
}

/** Only Discover/refine requests live here. Collection creation has its existing actor/journal. */
@Serializable internal data class DiscoveryReviewRecord(
    val version: Int = 1,
    val origin: String,
    val authority: DiscoveryAuthority,
    val query: String,
    val filters: SearchMediaFilters,
    val current: DiscoveryOperation? = null,
    val pending: DiscoveryPreparedCommand? = null,
    val cancelRequested: Boolean = false,
    val submissionRejected: Boolean = false,
    val resolvedRequestId: String? = null,
    val selected: List<SearchMediaId> = emptyList(),
    val kept: List<SearchMediaId> = emptyList(),
    val excluded: List<SearchMediaId> = emptyList(),
    val retainedChoices: List<DiscoveryChoice> = emptyList(),
    val draft: DiscoveryRefinementDraft? = null,
    val saveTitle: String? = null,
    val savePinned: List<SearchMediaId> = emptyList(),
    val history: List<DiscoveryReviewCheckpoint> = emptyList(),
    @EncodeDefault(EncodeDefault.Mode.NEVER) val additions: List<DiscoveryConsideredCandidate> = emptyList(),
    @EncodeDefault(EncodeDefault.Mode.NEVER) val consideredView: DiscoveryConsideredView? = null,
) {
    fun validate() {
        require(version == 1 && origin.length <= 2048 && query.isNotBlank() && query.toByteArray().size <= 32768)
        require(discoveryUuid(authority.ownerId) && discoveryUuid(authority.serverId))
        pending?.validate()
        resolvedRequestId?.let { require(discoveryUuid(it)) }
        listOf(selected, kept, excluded).forEach { ids -> require(ids.distinct().size == ids.size && ids.all { it.isDiscoveryWork() }) }
        require(excluded.size <= 256 && kept.none { it in excluded })
        require(retainedChoices.size <= 512 && retainedChoices.map { it.mediaId }.distinct().size == retainedChoices.size)
        require(draft == null || draft.instruction.toByteArray().size <= 8192)
        require(saveTitle == null || saveTitle.toByteArray().size <= 8192)
        require(savePinned.distinct().size == savePinned.size && savePinned.all { it.isDiscoveryWork() && it !in excluded })
        require(additions.size <= 100_000 && additions.map { it.mediaId }.distinct().size == additions.size)
        require(additions.all { it.mediaId.isDiscoveryWork() && it.addable && current?.record?.proposal?.choices?.none { c -> c.mediaId == it.mediaId } == true })
        require(additions.isEmpty() || current?.consideredBinding() != null)
        consideredView?.let { view -> require(view.history.size <= 100_000 && (view.history + listOf(view.cursor)).all { it == null || it.length in 1..4096 }) }
        require(history.size <= 50 && history.map { it.operation.requestId }.distinct().size == history.size)
        require(history.all { it.operation.authority == authority })
    }
    override fun toString() = "DiscoveryReviewRecord(version=$version, pending=${pending?.kind})"
    fun checkpoint() = current?.let { DiscoveryReviewCheckpoint(it, selected.toList(), kept.toList(), excluded.toList(), additions.toList()) }
    fun archivedCurrent() = (history + listOfNotNull(checkpoint())).asReversed().distinctBy { it.operation.requestId }.asReversed().takeLast(50)
}

/** No query text or artwork from an older access grant is exposed in the picker. */
internal data class PausedDraft(val key: String, val updated: Long) {
    val label: String get() = java.text.DateFormat.getDateTimeInstance(
        java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT).format(java.util.Date(updated))
}

internal data class DiscoveryReviewState(
    val phase: DiscoveryReviewPhase = DiscoveryReviewPhase.Restoring,
    val record: DiscoveryReviewRecord? = null,
    val message: String? = null,
    val busy: Boolean = false,
    /** New after process recreation; an old Save receipt cannot resurrect this caller. */
    val visitId: String = java.util.UUID.randomUUID().toString(),
    /** Read-only collection receipt handoff; the existing collection journal remains sole writer. */
    val collectionRecovery: DiscoveryCollectionRecoveryOutcome? = null,
    val considered: DiscoveryConsideredState = DiscoveryConsideredState(),
    val additionsVerified: Boolean = true,
    /** Scoped to the pending command. Completed measurements live on its verified operation. */
    val progress: BuilderProgress? = null,
    val progressSequence: Int = -1,
    val progressRun: String? = null,
    val missedStatus: Boolean = false,
    val canPause: Boolean = false,
    val paused: List<PausedDraft> = emptyList(),
) {
    val stalled get() = !busy && phase in setOf(DiscoveryReviewPhase.Unknown, DiscoveryReviewPhase.Blocked)
    // The server may keep reporting "running" after a lost cancellation.
    // A confirmed local pause only stops observation. It preserves the command.
    val canSetAside get() = canPause && (stalled || pending && phase == DiscoveryReviewPhase.Running)
    val canReopen get() = paused.isNotEmpty() && !pending && !busy &&
        phase in setOf(DiscoveryReviewPhase.Ready, DiscoveryReviewPhase.Failed, DiscoveryReviewPhase.Retired)
    val editable get() = phase == DiscoveryReviewPhase.Ready && additionsVerified && !busy && record?.pending == null && record?.current != null
    val pending get() = record?.pending != null
    val choices get() = record?.current?.record?.proposal?.choices.orEmpty() + if (additionsVerified) record?.additions.orEmpty().map { it.choice() } else emptyList()
    val workingIds get() = record?.current?.record?.proposal?.choices.orEmpty().map { it.mediaId } + record?.additions.orEmpty().map { it.mediaId }
    val consideredOpen get() = record?.consideredView != null && !pending
    val canBrowseConsidered get() = editable && record?.current?.consideredBinding() != null
    val reviewedIds get() = workingIds.filter { it !in record?.excluded.orEmpty() }
    val canContinueEvaluation get() = editable && record?.current?.record?.proposal?.canContinueEvaluation == true &&
        record.excluded.none { excluded -> choices.any { it.mediaId == excluded } }
    val canSave get() = editable && reviewedIds.isNotEmpty() && record?.current?.rule?.useWatchHistory == false
    val draftError: String? get() {
        val draft = record?.draft ?: return null
        if (record.current?.rule?.steering.orEmpty().size >= 8) return "Start a new draft to make more changes."
        if (draft.instruction.isBlank()) return "Describe what should change."
        if (draft.instruction.toByteArray(Charsets.UTF_8).size > 512) return "Use up to 512 UTF-8 bytes."
        val quality = (draft.target as? DiscoveryRefinementTarget.Quality)?.quality
        if (quality != null && (quality.isBlank() || quality.toByteArray(Charsets.UTF_8).size > 160)) return "Use up to 160 UTF-8 bytes for a quality."
        if (draft.scope == DiscoveryDraftScope.Selection && record.selected.none { it in reviewedIds }) return "Select at least one title."
        if (draft.scope == DiscoveryDraftScope.Selection && record.excluded.any { id -> choices.any { it.mediaId == id } })
            return "Refine the remaining picks to apply removals."
        return null
    }
    fun saveReview(): ReviewedDiscoveryForSave? {
        if (!canSave || record?.saveTitle == null) return null
        val operation = record.current ?: return null
        return ReviewedDiscoveryForSave(operation.authority, operation.record.proposalId ?: return null,
            operation.proposalRevision ?: return null,
            operation.record.proposal?.evaluation?.get("revision")?.jsonPrimitive?.contentOrNull,
            reviewedIds, operation.rule, record.excluded, record.savePinned.filter { it in reviewedIds }, operation.canonicalAuthority, operation.canonicalRule)
    }
}

/** Same versioned canonical plan digest used by the server, with semantic array order intact. */
internal fun discoveryPlanHash(plan: JsonObject): String {
    fun sorted(value: JsonElement): JsonElement = when (value) {
        is JsonObject -> JsonObject(value.entries.sortedBy { it.key }.associate { it.key to sorted(it.value) })
        is JsonArray -> JsonArray(value.map(::sorted))
        else -> value
    }
    val hash = MessageDigest.getInstance("SHA-256")
    hash.update("ferrex-lab-v1\u0000".toByteArray(Charsets.UTF_8)); hash.update(sorted(plan).toString().toByteArray(Charsets.UTF_8))
    return "v1:" + hash.digest().joinToString("") { "%02x".format(it) }
}
internal val DiscoveryProposal.canContinueEvaluation get() = runCatching {
    val plan = queryPlan ?: return@runCatching false
    val evidence = evaluation ?: return@runCatching false
    plan["version"]?.jsonPrimitive?.intOrNull == 4 && evidence["version"]?.jsonPrimitive?.intOrNull == 2 &&
        !evidence["revision"]?.jsonPrimitive?.contentOrNull.isNullOrBlank() &&
        discoveryPlanHash(plan) == evidence["query_plan_revision"]?.jsonPrimitive?.contentOrNull
}.getOrDefault(false)
