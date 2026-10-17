package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import com.ferrex.android.core.collections.*

internal data class PhoneCollectionNameBinding(
    val title: String,
    val error: String?,
    val canEdit: Boolean,
    val canConfirm: Boolean,
    val message: String?,
    val onChange: (String) -> Unit,
    val onConfirm: () -> Unit,
    val onCancel: () -> Unit,
)

internal fun CollectionAuthoringDraft.sameNameSubject(origin: CollectionAuthoringDraft): Boolean = when {
    this is CollectionAuthoringDraft.Browse && origin is CollectionAuthoringDraft.Browse ->
        capture == origin.capture && preview == origin.preview && base == origin.base
    this is CollectionAuthoringDraft.Members && origin is CollectionAuthoringDraft.Members -> plan.snapshot == origin.plan.snapshot
    else -> false
}

/** Root opens a visit for an admitted draft. The selected composition owns confirm/cancel semantics. */
@Composable
internal fun rememberPhoneCollectionNameBinding(
    controller: CollectionAuthoringController?,
    binding: CollectionAuthoringBinding?,
    origin: CollectionAuthoringDraft,
    visitCurrent: () -> Boolean,
    confirm: (String) -> Unit,
    cancel: (String) -> Unit,
): PhoneCollectionNameBinding {
    val empty = remember { mutableStateOf(CollectionAuthoringState()) }
    val observed by controller?.state?.collectAsState() ?: empty
    val state = observed.takeIf { binding != null && it.binding == binding } ?: CollectionAuthoringState()
    val draft = state.draft?.takeIf { it.sameNameSubject(origin) }
    fun current(): CollectionAuthoringDraft? {
        if (!visitCurrent() || binding == null) return null
        val live = controller?.state?.value ?: return null
        if (live.binding != binding || live.busy || live.storageBlocked || live.pending != null || live.draftNeedsReload) return null
        return live.draft?.takeIf { it.sameNameSubject(origin) }
    }
    val editable = draft != null && current() != null
    return PhoneCollectionNameBinding(draft?.title.orEmpty(), draft?.title?.let(::collectionTitleError), editable,
        editable && draft?.title?.let(::collectionTitleError) == null, state.message,
        // Read the current rotated ID for typing within this same subject/visit, never another draft.
        onChange = { title -> current()?.let { controller?.rename(it.id, title) } },
        onConfirm = { current()?.takeIf { collectionTitleError(it.title) == null }?.let { confirm(it.id) } },
        onCancel = { current()?.let { cancel(it.id) } },
    )
}
