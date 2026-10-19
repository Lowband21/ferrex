package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import com.ferrex.android.core.collections.*

internal class PhoneCollectionMemberSelection(val itemKey: String?, val select: (String) -> Unit)

/** Root presentation state: adaptive Library leaves never become selection owners. */
@Composable
internal fun rememberPhoneCollectionMemberSelection(
    binding: CollectionAuthoringBinding?,
    rendered: CollectionAuthoringState,
    current: () -> CollectionAuthoringState?,
    editableCurrent: () -> Boolean,
): PhoneCollectionMemberSelection {
    val draft = rendered.draft as? CollectionAuthoringDraft.Members
    val snapshot = draft?.plan?.snapshot
    var selected by key("collection-library-member-selection", binding, snapshot?.state?.collection_id,
        snapshot?.observation, rendered.generation) {
        rememberSaveable { mutableStateOf(draft?.plan?.orderKeys?.firstOrNull()) }
    }
    val keys = draft?.plan?.orderKeys.orEmpty()
    val selectedKey = selected?.takeIf { it in keys } ?: keys.firstOrNull()
    return PhoneCollectionMemberSelection(selectedKey) { key ->
        val live = current()
        val liveDraft = live?.draft as? CollectionAuthoringDraft.Members
        if (binding != null && snapshot != null && live != null && liveDraft != null && editableCurrent() &&
            live.binding == binding && live.generation == rendered.generation && live.definition == snapshot.state &&
            liveDraft.plan.snapshot == snapshot && key in liveDraft.plan.orderKeys) selected = key
    }
}
