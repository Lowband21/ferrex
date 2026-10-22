package com.ferrex.android.core.companion.wire

/** ExpectedPlayback can carry a server-canonical cursor. Native observations have their own ordering.
 * Callers still validate exact fence/context, native evidence and original execution/local intent.
 * Legacy observations retain their original sequence admission rules.
 */
internal fun ReceiverSnapshot.reachesExpectedCursor(cursor: Long, legacyCursor: Long = sequence): Boolean = cursor > 0 &&
    if (nativeObservationRevision != null) nativeObservationRevision > 0 else legacyCursor >= cursor

internal fun ReceiverSnapshot.advancesExpectedCursor(cursor: Long): Boolean = cursor > 0 &&
    if (nativeObservationRevision != null) nativeObservationRevision > 0 else sequence > cursor
