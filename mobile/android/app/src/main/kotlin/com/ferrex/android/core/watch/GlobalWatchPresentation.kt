package com.ferrex.android.core.watch

import com.ferrex.android.core.companion.wire.MediaId
import com.ferrex.android.core.companion.wire.WireUuid
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.flow.StateFlow

internal data class GlobalWatchFence(val binding: GlobalWatchBinding, val generation: Long)
internal data class GlobalWatchFeatures(val manual: Boolean = false, val undo: Boolean = false)
internal enum class ManualWatchPhase { Sending, RecoveryRequired, Committed, Rejected, StorageBlocked }
internal data class ManualWatchStatus(val commandId: WireUuid?, val phase: ManualWatchPhase, val message: String? = null)
internal data class GlobalWatchState(val binding: GlobalWatchBinding? = null, val generation: Long = 0,
    val items: Map<MediaId, GlobalWatchItem> = emptyMap(), val watchRevision: Long? = null,
    val loading: Boolean = false, val error: String? = null, val manual: ManualWatchStatus? = null,
    val lastReceipt: ManualWatchReceipt? = null, val features: GlobalWatchFeatures = GlobalWatchFeatures())
internal sealed interface ManualWatchOutcome {
    data class Committed(val receipt: ManualWatchReceipt) : ManualWatchOutcome
    data class Rejected(val message: String) : ManualWatchOutcome
    data class RecoveryRequired(val commandId: WireUuid, val message: String) : ManualWatchOutcome
    data class Unavailable(val message: String) : ManualWatchOutcome
}
/** Immutable displayed subject. Its callbacks retain this revision, scope, visit and original action. */
internal data class GlobalWatchPresentation(val target: MediaId, val item: GlobalWatchItem?, val loading: Boolean,
    val error: String?, val operation: ManualWatchStatus?, val markWatched: (() -> Deferred<ManualWatchOutcome>)?,
    val markUnwatched: (() -> Deferred<ManualWatchOutcome>)?, val undo: (() -> Deferred<ManualWatchOutcome>)?,
    val recover: (() -> Deferred<ManualWatchOutcome>)?)
/** Owned once by WatchRepository. Phone supplies its retained visit-current predicate; no Channel cache/journal. */
internal interface GlobalWatchPresentationPort {
    val state: StateFlow<GlobalWatchState>
    fun refresh(targets: List<MediaId>): Deferred<Boolean>
    fun presentation(target: MediaId, visitCurrent: () -> Boolean): GlobalWatchPresentation
    fun recover(originalCommandId: WireUuid): Deferred<ManualWatchOutcome>
}
