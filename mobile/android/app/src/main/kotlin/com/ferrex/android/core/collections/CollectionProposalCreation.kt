package com.ferrex.android.core.collections

import com.ferrex.android.core.home.HomeJsonBounds
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.util.UUID

internal const val COLLECTION_PROPOSAL_COMMAND = "create_from_proposal"
internal const val COLLECTION_PROPOSAL_MAX_BYTES = 16 * 1024 * 1024
internal enum class CollectionAuthoringProtocol { BrowseEdit, ProposalCreation }

/** P2 supplies the canonical server authority/rule, explicit overlays and current reviewed order.
 * Keeps are deliberately absent. The actor allocates request_id after restoring its single slot.
 * reviewVisitId is memory-only; it cannot resurrect a caller after process restart.
 */
internal data class CollectionProposalSaveCapture(
    val binding: CollectionAuthoringBinding,
    val reviewVisitId: String,
    val authority: JsonObject,
    val proposalId: String,
    val proposalRevision: String,
    val evidenceRevision: String?,
    val reviewedMediaIds: List<CollectionMediaId>,
    val rule: JsonObject,
    val title: String,
    val refreshIntervalMinutes: Int,
    val automatic: Boolean,
    val pinnedMediaIds: List<CollectionMediaId>,
    val excludedMediaIds: List<CollectionMediaId>,
) {
    /** Detach caller-owned collections before queuing asynchronous work. */
    fun snapshot() = copy(
        authority = collectionAuthoringJson.parseToJsonElement(authority.toString()).jsonObject,
        rule = collectionAuthoringJson.parseToJsonElement(rule.toString()).jsonObject,
        reviewedMediaIds = reviewedMediaIds.toList(), pinnedMediaIds = pinnedMediaIds.toList(),
        excludedMediaIds = excludedMediaIds.toList(),
    )

    fun request(requestId: String): CollectionProposalCreationRequest {
        require(reviewVisitId.isNotBlank() && reviewVisitId.toByteArray(Charsets.UTF_8).size <= 256)
        return CollectionProposalCreationRequest(requestId, authority, proposalId, proposalRevision,
            evidenceRevision, reviewedMediaIds, rule, title.trim(), refreshIntervalMinutes, automatic,
            pinnedMediaIds, excludedMediaIds).also { it.validate(); it.validateBinding(binding) }
    }
}

/** Actual live:create-from-proposal wire contract; no Browse/Edit schema or payload_hash fields. */
@Serializable internal data class CollectionProposalCreationRequest(
    val request_id: String,
    val authority: JsonObject,
    val proposal_id: String,
    val proposal_revision: String,
    val evidence_revision: String?,
    val reviewed_media_ids: List<CollectionMediaId>,
    val rule: JsonObject,
    val title: String,
    val refresh_interval_minutes: Int,
    val automatic: Boolean,
    val pinned_media_ids: List<CollectionMediaId>,
    val excluded_media_ids: List<CollectionMediaId>,
) {
    fun validate() {
        proposalUuid(request_id); proposalUuid(proposal_id)
        validateProposalAuthority(authority)
        require(proposal_revision.isNotBlank() && proposal_revision.toByteArray(Charsets.UTF_8).size <= 32768)
        evidence_revision?.let { require(it.isNotBlank() && it.toByteArray(Charsets.UTF_8).size <= 32768) }
        require(collectionTitleError(title) == null && title == title.trim())
        require(refresh_interval_minutes in 15..43_200)
        require(reviewed_media_ids.isNotEmpty() && reviewed_media_ids.size <= 100_000)
        require(pinned_media_ids.size <= 100_000 && excluded_media_ids.size <= 256)
        listOf(reviewed_media_ids, pinned_media_ids, excluded_media_ids).forEach { ids ->
            require(ids.all { it.kind in setOf("movie", "series") } && ids.toSet().size == ids.size)
        }
        val reviewed = reviewed_media_ids.toHashSet()
        require(pinned_media_ids.all { it in reviewed } && excluded_media_ids.none { it in reviewed })
        require(rule.getValue("version").jsonPrimitive.int == 1)
        // A live policy cannot retain watch-history consent. Never silently remove it.
        require(!rule.getValue("use_watch_history").jsonPrimitive.boolean)
        rule.getValue("library_ids").jsonArray.forEach { authoringUuid(it.jsonPrimitive.content) }
    }

    fun validateBinding(binding: CollectionAuthoringBinding) {
        require(proposalAuthorityMatches(authority, binding))
        require(rule.getValue("library_ids").jsonArray.all { it.jsonPrimitive.content in binding.index.route.permittedLibraries })
    }

    fun validateReceipt(receipt: CollectionProposalCreationReceipt) {
        validate()
        require(receipt.request_id == request_id && receipt.authority == authority &&
            receipt.proposal_id == proposal_id && receipt.proposal_revision == proposal_revision &&
            receipt.rule == rule && receipt.members == reviewed_media_ids &&
            receipt.pinned == pinned_media_ids && receipt.excluded == excluded_media_ids)
        proposalUuid(receipt.collection_id)
        require(receipt.collection_revision >= 0 && receipt.version.policy >= 0 &&
            receipt.version.membership >= 0 && receipt.version.overlay >= 0)
        // collection_available=false is still a confirmed original transaction after deletion.
    }

    fun command(): CollectionAuthoringCommand {
        validate()
        val body = collectionAuthoringJson.encodeToString(serializer(), this)
        require(body.toByteArray(Charsets.UTF_8).size <= COLLECTION_PROPOSAL_MAX_BYTES)
        HomeJsonBounds.check(body, maxArray = 100_000)
        return CollectionAuthoringCommand(COLLECTION_PROPOSAL_COMMAND, request_id, null, body)
    }
}

@Serializable internal data class CollectionProposalCreationReceipt(
    val request_id: String,
    val authority: JsonObject,
    val collection_id: String,
    val collection_revision: Long,
    val version: CollectionLiveVersion,
    val proposal_id: String,
    val proposal_revision: String,
    val rule: JsonObject,
    val members: List<CollectionMediaId>,
    val pinned: List<CollectionMediaId>,
    val excluded: List<CollectionMediaId>,
    val replayed: Boolean,
    val collection_available: Boolean,
)

internal data class CollectionProposalSaveResult(
    val receipt: CollectionProposalCreationReceipt,
    val binding: CollectionAuthoringBinding,
    val generation: Long,
    val reviewVisitId: String?,
)

internal fun proposalAuthorityMatches(authority: JsonObject, binding: CollectionAuthoringBinding): Boolean =
    runCatching {
        validateProposalAuthority(authority)
        authority.getValue("owner_id").jsonPrimitive.content == binding.scope.account &&
            authority.getValue("server_id").jsonPrimitive.content == binding.scope.server &&
            authority.getValue("policy_revision").jsonPrimitive.long == binding.index.policy &&
            authority.getValue("corpus_revision").jsonPrimitive.long == binding.index.corpus
    }.getOrDefault(false)

private fun validateProposalAuthority(authority: JsonObject) {
    proposalUuid(authority.getValue("owner_id").jsonPrimitive.content)
    proposalUuid(authority.getValue("server_id").jsonPrimitive.content)
    require(authority.getValue("policy_revision").jsonPrimitive.long >= 0 &&
        authority.getValue("corpus_revision").jsonPrimitive.long >= 0)
}

private fun proposalUuid(value: String) {
    authoringUuid(value)
    require(UUID.fromString(value) != UUID(0, 0))
}
