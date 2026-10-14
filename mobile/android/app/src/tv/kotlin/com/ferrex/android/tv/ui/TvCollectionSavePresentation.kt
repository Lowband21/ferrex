package com.ferrex.android.tv.ui

import com.ferrex.android.core.collections.*

/** Captures the displayed layer; the shared owner keeps every operation after dismissal. */
internal data class TvCollectionSavePresentation(
    val layerId: String,
    val target: CollectionSaveTarget,
    val actions: List<TvCollectionAction>,
    val dismiss: () -> Unit,
)

internal fun tvCollectionSavePresentation(
    state: CollectionSaveState,
    controller: CollectionSaveController,
    viewCurrent: () -> Boolean,
    onInspect: (CollectionSaveOperation) -> Unit,
    onDismissed: () -> Unit,
): TvCollectionSavePresentation? {
    val chooser = state.chooser
    val operation = state.visibleOperation
    if (state.authority == null || (chooser == null && operation == null)) return null
    val id = chooser?.id ?: operation!!.id
    val target = chooser?.target ?: operation!!.target
    fun current(): Boolean {
        if (!viewCurrent()) return false
        val live = controller.state.value
        return live.authority == state.authority &&
            (if (chooser != null) live.chooser?.let { it.id == id && it.target == target } == true
            else live.visibleOperation?.let { it.id == id && it.target == target } == true)
    }
    val dismiss = { if (current()) { controller.dismiss(id); onDismissed() }; Unit }
    val actions = buildList {
        chooser?.let { choice ->
            choice.destinations.forEach { destination ->
                add(TvCollectionAction("destination:${destination.identity.id}", destination.title, !choice.loading) {
                    if (current()) controller.choose(choice.id, destination.identity.id)
                })
            }
            if (choice.error != null) add(TvCollectionAction("retry", "Retry") { if (current()) controller.open(choice.target) })
        }
        operation?.let { op ->
            if (op.canRead) add(TvCollectionAction("read", "Check again") { if (current()) controller.readMembership(op.id) })
            if (op.canRetrySave) add(TvCollectionAction("retry-save", "Save") { if (current()) controller.retryAbsent(op.id) })
            if (op.canUndo) add(TvCollectionAction("undo", "Undo") { if (current()) controller.undo(op.id) })
            add(TvCollectionAction("inspect", "View collection", !op.busy) {
                val live = controller.state.value.visibleOperation
                if (current() && live?.id == op.id && !live.busy) onInspect(live)
            })
        }
        add(TvCollectionAction("close", "Close", select = dismiss))
    }
    return TvCollectionSavePresentation(id, target, actions, dismiss)
}
