package com.ferrex.android.ui.home

import com.ferrex.android.core.home.*

internal data class PhoneHomeManagementRow(val source: HomeRow, val preference: HomePreference)

/** Full preferences and scoped intents; either pending composition consumes the same server choices. */
internal data class PhoneHomeManagementBinding(
    val rows: List<PhoneHomeManagementRow>,
    val enrollment: HomeEnrollment?,
    val recommendedKeys: Set<String>,
    val canEdit: Boolean,
    val message: String?,
    val onHidden: (String, Boolean) -> Unit,
    val onPinned: (String, Boolean) -> Unit,
    val onMove: (String, Int) -> Unit,
    val onSave: () -> Unit,
    val onCancel: () -> Unit,
    val isCurrent: () -> Boolean = { false },
    val visitId: String? = null,
)

/** Caller supplies admitted state and actor-time expected-ID ports; projecting performs no operation. */
internal fun phoneHomeManagementBinding(
    rendered: HomeState,
    currentState: () -> HomeState?,
    visitCurrent: () -> Boolean,
    edit: (String, List<HomePreference>) -> Unit,
    save: (String, List<HomePreference>, HomeSuggestionAction?) -> Unit,
    cancel: (String) -> Unit,
): PhoneHomeManagementBinding {
    val home = rendered.home
    val draft = rendered.draft
    val catalog = home?.rows.orEmpty().associateBy { it.row_key }.toMutableMap().apply {
        when (draft?.channels) {
            is HomeChannelsChange.Set -> if (home?.channelsSupported == true && "channels" !in this) {
                // A staged presentation choice is not an authorized channel summary or a saved row.
                put("channels", HomeRow("channels", HomeRowKind.Channels, "Channels", size, false, false,
                    HomeRowState.Empty, emptyList(), false))
            }
            is HomeChannelsChange.Remove -> remove("channels")
            else -> Unit
        }
    }
    val valid = home != null && draft != null && runCatching {
        homePreferences(draft.rows, sourceAware = home.schema_version == 2)
        require(draft.rows.map { it.row_key }.toSet() == catalog.keys)
    }.isSuccess
    val preferences = draft?.rows.orEmpty().sortedBy { it.position }
    val rows = if (valid) preferences.map { PhoneHomeManagementRow(catalog.getValue(it.row_key), it) } else emptyList()
    fun current(): Boolean {
        if (!valid || !visitCurrent()) return false
        val expectedHome = home ?: return false
        val expectedDraft = draft ?: return false
        val live = currentState() ?: return false
        return live.status == HomeStatus.Ready && !live.storageBlocked && live.recovery == null && live.draft?.id == expectedDraft.id &&
            live.home?.let { it.server_id == expectedHome.server_id && it.authority == expectedHome.authority &&
                it.layout_revision == expectedHome.layout_revision && it.catalog_revision == expectedHome.catalog_revision } == true
    }
    fun change(update: (List<HomePreference>) -> List<HomePreference>) {
        if (!current()) return
        val next = update(preferences)
        if (next != preferences && runCatching { homePreferences(next) }.isSuccess) edit(requireNotNull(draft).id, next)
    }
    return PhoneHomeManagementBinding(rows, home?.suggestions?.enrollment,
        home?.suggestions?.takeIf { it.version == 1L }?.recommended_row_keys.orEmpty().toSet(), current(),
        rendered.message ?: if (home != null && draft != null && !valid) "Home choices no longer match the current catalog" else null,
        onHidden = { key, hidden -> if (key in catalog) change { values -> values.map { if (it.row_key == key) it.copy(hidden = hidden) else it } } },
        onPinned = { key, pinned -> if (key in catalog) change { values -> values.map { if (it.row_key == key) it.copy(pinned = pinned) else it } } },
        onMove = { key, delta ->
            if (delta in setOf(-1, 1)) change { values ->
                val from = values.indexOfFirst { it.row_key == key }
                if (from < 0) values else values.toMutableList().apply {
                    val to = (from + delta).coerceIn(indices)
                    add(to, removeAt(from))
                }.mapIndexed { position, value -> value.copy(position = position) }
            }
        },
        onSave = { if (current()) save(requireNotNull(draft).id, preferences, draft.suggestionAction) },
        onCancel = {
            val live = currentState()
            if (visitCurrent() && draft != null && live?.draft?.id == draft.id && home != null &&
                live.home?.let { it.server_id == home.server_id && it.authority == home.authority } == true) cancel(draft.id)
        }, isCurrent = ::current,
    )
}
