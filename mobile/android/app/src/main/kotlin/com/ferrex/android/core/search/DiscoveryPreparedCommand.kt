package com.ferrex.android.core.search

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.security.MessageDigest

internal val DiscoveryCommandJson = Json { encodeDefaults = true; explicitNulls = true; ignoreUnknownKeys = false }

@Serializable
enum class DiscoveryCommandKind { Discover, Refine }

/** Exact wire bytes are private recovery data, never query text or a user-editable draft. */
@Serializable
data class DiscoveryPreparedCommand private constructor(
    val version: Int,
    val kind: DiscoveryCommandKind,
    val requestId: String,
    val body: String,
    val bodySha256: String,
) {
    override fun toString() = "DiscoveryPreparedCommand(version=$version, kind=$kind, requestId=$requestId)"
    fun validate() {
        require(version == 1 && discoveryUuid(requestId) && body.toByteArray().size <= MAX_BYTES)
        require(bodySha256 == sha(body))
        when (kind) {
            DiscoveryCommandKind.Discover -> {
                val request = DiscoveryCommandJson.decodeFromString<DiscoveryRequest>(body)
                require(request.requestId == requestId && request.prompt.isNotBlank() && request.prompt.toByteArray(Charsets.UTF_8).size <= 2048)
                require(request.referenceMediaIds.all { it.isDiscoveryWork() })
            }
            DiscoveryCommandKind.Refine -> {
                val request = DiscoveryCommandJson.decodeFromString<DiscoveryRefinementRequest>(body)
                require(request.requestId == requestId && discoveryUuid(request.baseProposalId) && request.baseRevision.isNotBlank())
                require((request.continueEvaluation || request.steering.instruction.isNotBlank()) && request.steering.instruction.toByteArray().size <= 512)
                works(request.reviewedMediaIds); works(request.keepMediaIds); works(request.excludeMediaIds)
                require(request.keepMediaIds.all { it in request.reviewedMediaIds } && request.excludeMediaIds.all { it in request.reviewedMediaIds } &&
                    request.keepMediaIds.none { it in request.excludeMediaIds })
                when (val scope = request.scope) {
                    DiscoveryRefinementScope.Remaining -> Unit
                    is DiscoveryRefinementScope.Selection -> { works(scope.mediaIds); require(scope.mediaIds.isNotEmpty() && scope.mediaIds.all { it in request.reviewedMediaIds }) }
                }
                when (val target = request.steering.target) {
                    DiscoveryRefinementTarget.Results -> Unit
                    is DiscoveryRefinementTarget.Title -> require(target.mediaId.isDiscoveryWork())
                    is DiscoveryRefinementTarget.Quality -> require(target.mediaId.isDiscoveryWork() && target.quality.isNotBlank() && target.quality.toByteArray().size <= 160)
                }
            }

        }
    }

    companion object {
        const val MAX_BYTES = 2 * 1024 * 1024
        fun discover(request: DiscoveryRequest) = prepare(DiscoveryCommandKind.Discover, request.requestId, DiscoveryCommandJson.encodeToString(request))
        fun refine(request: DiscoveryRefinementRequest) = prepare(DiscoveryCommandKind.Refine, request.requestId, DiscoveryCommandJson.encodeToString(request))
        private fun prepare(kind: DiscoveryCommandKind, id: String, body: String) =
            DiscoveryPreparedCommand(1, kind, id, body, sha(body)).also { it.validate() }
        private fun sha(value: String) = MessageDigest.getInstance("SHA-256").digest(value.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
        private fun works(ids: List<SearchMediaId>) { require(ids.distinct().size == ids.size && ids.all { it.isDiscoveryWork() }) }
    }
}

sealed interface DiscoverySubmission {
    data class Started(val response: DiscoveryStartResponse) : DiscoverySubmission
}
