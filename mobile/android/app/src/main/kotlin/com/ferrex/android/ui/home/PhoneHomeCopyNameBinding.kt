package com.ferrex.android.ui.home

import com.ferrex.android.core.collections.collectionTitleError
import com.ferrex.android.core.home.*

internal data class PhoneHomeCopyNameBinding(
    val sourceTitle: String,
    val title: String,
    val error: String?,
    val canEdit: Boolean,
    val canConfirm: Boolean,
    val onChange: (String) -> Unit,
    val onConfirm: () -> Unit,
    val onCancel: () -> Unit,
)

/** Local controlled name only. Root dispatches the existing copy command with the captured catalog. */
internal fun phoneHomeCopyNameBinding(
    origin: HomeResponse,
    rowKey: String,
    title: String,
    currentState: () -> HomeState?,
    currentTitle: () -> String,
    visitCurrent: () -> Boolean,
    editTitle: (String) -> Unit,
    copy: (String, String, String) -> Unit,
    cancel: () -> Unit,
): PhoneHomeCopyNameBinding {
    val row = origin.rows.firstOrNull { it.row_key == rowKey }
    fun copyable(value: HomeRow?) = value != null && value.can_copy && value.kind != HomeRowKind.ContinueWatching &&
        value.source !is HomeSource.Collection && value.source !is HomeSource.Unsupported
    fun current(): Boolean {
        if (!visitCurrent() || !copyable(row)) return false
        val state = currentState() ?: return false
        val home = state.home ?: return false
        return state.status == HomeStatus.Ready && !state.storageBlocked && state.recovery == null &&
            home.server_id == origin.server_id && home.authority == origin.authority && home.catalog_revision == origin.catalog_revision &&
            copyable(home.rows.firstOrNull { it.row_key == rowKey })
    }
    val editable = current()
    return PhoneHomeCopyNameBinding(row?.title.orEmpty(), title, collectionTitleError(title), editable,
        editable && collectionTitleError(title) == null,
        onChange = { value -> if (current() && value.toByteArray(Charsets.UTF_8).size <= 4096) editTitle(value) },
        onConfirm = {
            if (current()) currentTitle().takeIf { collectionTitleError(it) == null }?.let { copy(rowKey, it, origin.catalog_revision) }
        },
        onCancel = { if (visitCurrent()) cancel() },
    )
}
