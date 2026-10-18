package com.ferrex.android.ui.admin

import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable

internal data class AccountPermissionRowDraft(val expanded: Boolean = false, val reason: String = "")

/** Presentation drafts only; the server remains the permission authority. */
internal class AccountPermissionRows {
    private val drafts = mutableStateMapOf<String, AccountPermissionRowDraft>()

    operator fun get(permission: String) = drafts[permission] ?: AccountPermissionRowDraft()

    fun toggle(permission: String) {
        drafts[permission] = get(permission).let { it.copy(expanded = !it.expanded) }
    }

    fun editReason(permission: String, reason: String) {
        drafts[permission] = get(permission).copy(reason = reason)
    }

    companion object {
        val Saver = listSaver<AccountPermissionRows, Any>(
            save = { rows -> rows.drafts.flatMap { (permission, draft) -> listOf(permission, draft.expanded, draft.reason) } },
            restore = { saved ->
                AccountPermissionRows().apply {
                    saved.chunked(3).forEach { (permission, expanded, reason) ->
                        drafts[permission as String] = AccountPermissionRowDraft(expanded as Boolean, reason as String)
                    }
                }
            },
        )
    }
}

/** Call above lazy items, within AccountRouteState's identity and target scope. */
@Composable
internal fun rememberAccountPermissionRows(): AccountPermissionRows =
    rememberSaveable(saver = AccountPermissionRows.Saver) { AccountPermissionRows() }
