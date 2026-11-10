package com.ferrex.android.tv.ui

import com.ferrex.android.core.collections.*
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.SaveActionKind
import com.ferrex.presentation.core.SaveLayer

/** Captures the displayed layer; the shared owner keeps every operation after dismissal. */
internal data class TvCollectionSavePresentation(
    val layerId: ULong,
    val layer: SaveLayer,
    val actions: List<TvCollectionAction>,
    val dismiss: () -> Unit,
)

/** The shared controller's layer as remote-focusable actions, in Rust order (labels are Rust copy). */
internal fun tvCollectionSavePresentation(
    state: CollectionSaveState,
    controller: CollectionSaveController,
    viewCurrent: () -> Boolean,
    onInspect: (CollectionOpenRequest) -> Unit,
    onDismissed: () -> Unit,
): TvCollectionSavePresentation? {
    val layer = state.layer
    if (state.authority == null || layer == null) return null
    val id = layer.id
    fun current(): Boolean {
        if (!viewCurrent()) return false
        val live = controller.state.value
        return live.authority == state.authority && live.layer?.id == id
    }
    val dismiss = { if (current()) { controller.dismiss(id); onDismissed() }; Unit }
    val actions = buildList {
        layer.destinations.forEach { row ->
            add(TvCollectionAction("destination:${row.key}", if (row.needsCheck) "${row.title} · Needs membership check" else row.title, !layer.busy) {
                if (current()) controller.choose(id, row.key)
            })
        }
        layer.actions.forEach { action ->
            val enabled = action.availability is Availability.Enabled
            when (action.kind) {
                SaveActionKind.DISMISS -> add(TvCollectionAction("close", action.label.en, select = dismiss))
                SaveActionKind.CREATE_AND_SAVE -> add(TvCollectionAction("create", action.short.en, enabled) {
                    if (current()) controller.createAndSave(id)
                })
                else -> add(TvCollectionAction(action.kind.name.lowercase(), action.short.en, enabled) {
                    if (current()) controller.activate(id, action.kind)?.let(onInspect)
                })
            }
        }
    }
    return TvCollectionSavePresentation(id, layer, actions, dismiss)
}
