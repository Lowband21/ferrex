package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Frozen055 readback shape. Domain continuation locators/EOF execution remain server-only. */
@Serializable data class QueueEntry(@SerialName("entry_id") val entryId: WireUuid,
    @SerialName("operation_id") val operationId: WireUuid, val target: StartTarget)
@Serializable data class QueueSnapshot(val version: Int, val revision: Long, val entries: List<QueueEntry>,
    @SerialName("unavailable_entry_ids") val unavailableEntryIds: List<WireUuid>, val continuation: ContextKind?,
    @SerialName("boundary_pending") val boundaryPending: Boolean) {
    fun validate(maxEntries: Int) {
        require(version == 1 && revision >= 0 && entries.size <= maxEntries)
        require(entries.map { it.entryId }.distinct().size == entries.size)
        require(unavailableEntryIds.distinct().size == unavailableEntryIds.size && unavailableEntryIds.all { id -> entries.any { it.entryId == id } })
        require(entries.all { it.target is StartTarget.OrdinaryMedia && it.target.mediaId.playable })
    }
}
/** QueueChanged certifies server queue state, with no native execution identity/Started assertion. */
internal fun CommandReceipt.observedWitnessPresent(): Boolean = if (execution != Execution.Observed) true else when (val effect = observed) {
    is ObservedEffect.QueueChanged -> executionId == null && effect.revision > 0 && when (val command = action) {
        is Action.PlaySelected -> command.placement == Placement.Next && command.target is StartTarget.OrdinaryMedia && command.target.mediaId.playable
        is Action.QueueRemove -> effect.entryId == command.entryId && effect.revision > command.expectedQueueRevision
        is Action.QueueMove -> effect.entryId == command.entryId && effect.revision > command.expectedQueueRevision
        else -> false
    }
    null -> false
    else -> executionId != null
}
