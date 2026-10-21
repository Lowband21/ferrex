package com.ferrex.android.ui.companion

import com.ferrex.android.core.companion.*

/** A result belongs to its original request, independently of the currently selected receiver. */
internal fun CompanionState.retainedPlayResult(operationId: String?): CompanionPendingOperation? =
    operationId?.let { id -> operationJournal.singleOrNull { it.operation.id == id } }?.takeIf {
        it.operation.command is CompanionCommand.PlayItem && it.operation.authority == authority &&
            it.operation.generation == generation
    }

internal fun CompanionPendingOperation.playResultStatus(receiverChanged: Boolean): String? = when {
    status == CompanionOperationStatus.Observed -> when ((operation.command as? CompanionCommand.PlayItem)?.placement) {
        Placement.Now -> "Playback started on ${operation.selection.target.label}"
        Placement.Next -> "Added to queue on ${operation.selection.target.label}"
        null -> null
    }
    status == CompanionOperationStatus.Superseded -> "Request no longer active"
    receiverChanged && status == CompanionOperationStatus.Unknown -> "Previous playback outcome unconfirmed"
    receiverChanged && status in pendingStatuses -> "Previous request awaiting confirmation"
    else -> null
}

internal fun CompanionPendingOperation.playResultExplanation(receiverChanged: Boolean): String? = when {
    status == CompanionOperationStatus.Superseded ->
        "Its playback outcome was not confirmed. The request was not retried. Check the device before starting again."
    receiverChanged && status in pendingStatuses ->
        "The device selection changed. Check the original request before starting again; it will not be retried."
    else -> null
}
