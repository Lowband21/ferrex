package com.ferrex.android.ui.home

import androidx.compose.runtime.saveable.Saver
import com.ferrex.android.core.search.PhoneSearchMode
import com.ferrex.android.core.search.PhoneSearchState
import com.ferrex.android.navigation.PhoneViewport
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** A local editor belongs to this Search visit, rather than just a matching query. */
@Serializable
internal data class PhoneSearchRefinementVisit(
    val viewportKey: String,
    val generation: Long,
    val query: String,
    val reviewVisitId: String,
    val requestId: String,
    val proposalId: String,
    val proposalRevision: String,
    val authorizationEpoch: Long,
    val selectionVisitKey: String?,
)

internal fun phoneSearchRefinementVisit(state: PhoneSearchState, authorizationEpoch: Long,
    selectionVisitKey: String?): PhoneSearchRefinementVisit? {
    val review = state.review ?: return null
    val record = review.record ?: return null
    val operation = record.current ?: return null
    if (state.mode != PhoneSearchMode.Discovery || review.pending || record.query != state.query.trim() ||
        record.filters != state.hardFilters) return null
    return PhoneSearchRefinementVisit("${state.identityKey}:${state.resultTab.name}", state.generation, state.query.trim(),
        review.visitId, operation.requestId, operation.record.proposalId ?: return null,
        operation.proposalRevision ?: return null, authorizationEpoch, selectionVisitKey)
}

/** Presentation-only return state; it cannot restore or submit a Discovery command. */
@Serializable
internal data class PhoneSearchRefinementCaller(
    val visit: PhoneSearchRefinementVisit,
    val id: String,
    val viewport: PhoneViewport?,
    val resultLeadingIndex: Int? = null,
    val returning: Boolean = false,
) {
    fun cancel(expectedVisit: PhoneSearchRefinementVisit?, expectedId: String?) =
        takeIf { !returning && visit == expectedVisit && id == expectedId }?.copy(returning = true)

    fun returnViewport(expectedVisit: PhoneSearchRefinementVisit?, expectedId: String?) =
        viewport?.takeIf { returning && visit == expectedVisit && id == expectedId && it.key == visit.viewportKey }
}

internal val PhoneSearchRefinementCallerSaver = Saver<PhoneSearchRefinementCaller?, String>(
    save = { caller -> caller?.let { Json.encodeToString(PhoneSearchRefinementCaller.serializer(), it) } },
    restore = { saved -> runCatching { Json.decodeFromString(PhoneSearchRefinementCaller.serializer(), saved) }.getOrNull() },
)
