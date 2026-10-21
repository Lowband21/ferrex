package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*

/** Explicit consent tied to the original rejection and a fresh idle receiver, never an old execution permit. */
class CompanionSeparatePlaybackFrame internal constructor(val authority: CompanionAuthority, val receiver: ReceiverKey,
    val originalRejectedOperationId: String, val blockerOperationId: WireUuid, val blockerSequence: Long,
    internal val expected: ExpectedPlayback, val queueRevision: Long, internal val choice: CompanionReadFence)
