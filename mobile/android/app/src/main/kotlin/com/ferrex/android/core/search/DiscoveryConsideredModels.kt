package com.ferrex.android.core.search

import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

internal const val CONSIDERED_PAGE_SIZE = 40

@Serializable enum class DiscoveryConsideredSort { @SerialName("relevance") Relevance, @SerialName("title") Title, @SerialName("year") Year }
@Serializable data class DiscoveryCandidateJudgment(
    val version: Int,
    @SerialName("media_id") val mediaId: SearchMediaId,
    @SerialName("model_snapshot") val modelSnapshot: String,
    @SerialName("rubric_revision") val rubricRevision: String,
    @SerialName("query_plan_version") val queryPlanVersion: Int,
    @SerialName("evidence_hash") val evidenceHash: String,
    @SerialName("match_probability") val matchProbability: Double? = null,
    @SerialName("evidence_sufficient") val evidenceSufficient: Boolean? = null,
    val calibrated: Boolean = false,
)
@Serializable data class DiscoveryConsideredCandidate(
    @SerialName("media_id") val mediaId: SearchMediaId,
    val title: String,
    val year: Int? = null,
    val card: GlobalSearchCard? = null,
    @SerialName("evidence_hash") val evidenceHash: String,
    val judgment: DiscoveryCandidateJudgment? = null,
    @SerialName("estimated_match_probability") val estimatedMatchProbability: Double? = null,
    val classified: Boolean,
    val inspected: Boolean,
    val selected: Boolean,
    val uncertain: Boolean,
    val rank: Long,
    @SerialName("matched_filter_facts") val matchedFilterFacts: List<String> = emptyList(),
    @SerialName("deterministic_match") val deterministicMatch: Boolean = false,
) {
    // The existing desktop secondary-candidate rule; an unresolved fact is not a judgment.
    internal val addable get() = card != null && !selected && (classified || deterministicMatch)
    internal val status get() = buildList {
        add(if (deterministicMatch) "Catalog match" else if (classified) "Judged" else "Unresolved · Not yet judged")
        if (uncertain || judgment?.evidenceSufficient == false) add("Uncertain")
        add(if (inspected) "Inspected" else "Not inspected")
    }.joinToString(" · ")
    internal fun choice() = DiscoveryChoice(mediaId, title, card, matchedFilterFacts, status)
    internal fun valid(grant: ContentAccessSnapshot, operation: DiscoveryOperation): Boolean {
        if (!mediaId.isDiscoveryWork() || title.isBlank() || evidenceHash.isBlank() || rank < 0) return false
        if (card != null && (card.mediaId != mediaId || card.title != title || card.libraryId !in grant.permittedLibraryIds ||
                operation.rule.libraryIds.isNotEmpty() && card.libraryId !in operation.rule.libraryIds)) return false
        if (classified != (judgment != null)) return false
        if (estimatedMatchProbability != null && (!estimatedMatchProbability.isFinite() || estimatedMatchProbability !in 0.0..1.0)) return false
        val j = judgment ?: return true
        return j.version in 1..2 && j.mediaId == mediaId && j.evidenceHash == evidenceHash &&
            j.modelSnapshot.isNotBlank() && j.rubricRevision.isNotBlank() && j.queryPlanVersion > 0 &&
            operation.record.proposal?.queryPlan?.get("version")?.jsonPrimitive?.intOrNull?.let { it == j.queryPlanVersion } != false &&
            (j.matchProbability == null || j.matchProbability.isFinite() && j.matchProbability in 0.0..1.0) &&
            (estimatedMatchProbability == null || estimatedMatchProbability.isFinite() && estimatedMatchProbability in 0.0..1.0)
    }
}
@Serializable data class DiscoveryConsideredPage(
    val version: Int,
    @SerialName("proposal_id") val proposalId: String,
    @SerialName("proposal_revision") val proposalRevision: String,
    @SerialName("evidence_revision") val evidenceRevision: String,
    val items: List<DiscoveryConsideredCandidate>,
    @SerialName("next_cursor") val nextCursor: String? = null,
    val total: Long,
)
@Serializable data class DiscoveryConsideredIdentitiesRequest(@SerialName("media_ids") val mediaIds: List<SearchMediaId>)

internal data class DiscoveryConsideredBinding(val proposalId: String, val proposalRevision: String, val evidenceRevision: String) {
    fun admits(page: DiscoveryConsideredPage, operation: DiscoveryOperation, grant: ContentAccessSnapshot,
               cursor: String?, identities: List<SearchMediaId>? = null): Boolean =
        operation.authority.matches(grant) && page.version == 1 && page.proposalId == proposalId && page.proposalRevision == proposalRevision &&
            page.evidenceRevision == evidenceRevision && page.total >= page.items.size && page.items.size <= CONSIDERED_PAGE_SIZE &&
            page.items.map { it.mediaId }.distinct().size == page.items.size && page.items.all { it.valid(grant, operation) } &&
            (page.nextCursor == null || page.nextCursor.length in 1..4096 && page.nextCursor != cursor && page.items.isNotEmpty()) &&
            (identities == null || page.nextCursor == null && page.items.map { it.mediaId }.toSet() == identities.toSet())
}
internal fun DiscoveryOperation.consideredBinding(): DiscoveryConsideredBinding? {
    val evaluation = record.proposal?.evaluation ?: return null
    if (evaluation["version"]?.jsonPrimitive?.intOrNull !in 1..2) return null
    val evidence = evaluation["revision"]?.jsonPrimitive?.contentOrNull?.takeIf { it.isNotBlank() } ?: return null
    return DiscoveryConsideredBinding(record.proposalId ?: return null, proposalRevision ?: return null, evidence)
}

/** Display preferences only; no command, credentials or inferred membership. */
@Serializable internal data class DiscoveryConsideredView(
    val cursor: String? = null,
    val sort: DiscoveryConsideredSort = DiscoveryConsideredSort.Relevance,
    val history: List<String?> = emptyList(),
)
internal data class DiscoveryConsideredState(
    val binding: DiscoveryConsideredBinding? = null,
    val view: DiscoveryConsideredView? = null,
    val page: DiscoveryConsideredPage? = null,
    val loading: Boolean = false,
    val error: String? = null,
) {
    val key get() = "${binding?.proposalId}:${binding?.proposalRevision}:${binding?.evidenceRevision}:${view?.sort}:${view?.cursor}"
}

internal fun DiscoveryConsideredCandidate.searchRow(): SearchResultRow = card?.toServerRow(card.id, false, "Also considered", 0)?.copy(
    discoveryFacts = matchedFilterFacts, discoveryInterpretation = status)
    ?: SearchResultRow.CacheMiss(mediaId, "Unavailable title", "Details are unavailable for this stored title.", false, emptyList())
