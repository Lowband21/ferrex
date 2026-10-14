package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch

internal data class PhoneCollectionViewQueryBinding(
    val state: CollectionViewQueryState,
    val onApply: (LibraryBrowseQuery, BrowseMediaType?) -> Unit,
    val onSavedOrder: () -> Unit,
    val onRetry: () -> Unit,
    val onRefresh: () -> Unit,
)

/** Predicate and completion belong to the originating editor visit, not a later recomposition. */
internal suspend fun applyPhoneCollectionViewQuery(
    owner: CollectionViewQueryOwner,
    binding: CollectionAuthoringBinding,
    base: CollectionEditableSnapshot,
    query: LibraryBrowseQuery,
    mediaType: BrowseMediaType?,
    viewCurrent: () -> Boolean,
    onApplied: (CollectionViewQuerySelection) -> Unit,
): Boolean {
    if (!viewCurrent() || !owner.apply(binding, base, query, mediaType) || !viewCurrent()) return false
    val accepted = owner.current(binding, base)
    if (accepted.projection == null || accepted.appliedQuery != runCatching { query.canonical() }.getOrNull() || accepted.mediaType != mediaType)
        return false
    onApplied(CollectionViewQuerySelection(requireNotNull(accepted.appliedQuery), mediaType))
    return true
}

/** Root supplies its retained owner and existing controlled editor; no leaf owns reads or membership. */
@Composable
internal fun rememberPhoneCollectionViewQuery(
    owner: CollectionViewQueryOwner?,
    binding: CollectionAuthoringBinding?,
    base: CollectionEditableSnapshot?,
    online: Boolean,
    viewCurrent: () -> Boolean,
    onApplied: (CollectionViewQuerySelection) -> Unit,
): PhoneCollectionViewQueryBinding {
    val empty = remember { mutableStateOf(CollectionViewQueryState()) }
    val observed by owner?.state?.collectAsState() ?: empty
    val liveViewCurrent by rememberUpdatedState(viewCurrent)
    val liveOnline by rememberUpdatedState(online)
    val scope = rememberCoroutineScope()
    // Details/Play visibility is intentionally absent. Binding is local; this effect performs no read.
    LaunchedEffect(owner, binding, base) { owner?.bind(binding, base) }
    val state = if (online && observed.binding == binding && observed.base == base)
        owner?.current(binding, base) ?: CollectionViewQueryState()
    else CollectionViewQueryState()
    fun current() = owner != null && binding != null && base != null && liveOnline && liveViewCurrent() &&
        owner.current(binding, base).base == base
    return PhoneCollectionViewQueryBinding(state,
        onApply = { query, mediaType ->
            val originatingViewCurrent = viewCurrent
            val originatingApplied = onApplied
            if (current() && originatingViewCurrent()) scope.launch(start = CoroutineStart.UNDISPATCHED) {
                applyPhoneCollectionViewQuery(owner!!, binding!!, base!!, query, mediaType,
                    viewCurrent = { current() && originatingViewCurrent() }, onApplied = originatingApplied)
            }
        },
        onSavedOrder = { if (current()) owner!!.showSavedOrder(binding!!, base!!) },
        onRetry = { if (current() && !owner!!.current(binding, base).loading) scope.launch(start = CoroutineStart.UNDISPATCHED) {
            owner.retryRequested(binding!!, base!!)
        } },
        onRefresh = { if (current() && !owner!!.current(binding, base).loading) scope.launch(start = CoroutineStart.UNDISPATCHED) {
            owner.refreshApplied(binding!!, base!!)
        } },
    )
}
