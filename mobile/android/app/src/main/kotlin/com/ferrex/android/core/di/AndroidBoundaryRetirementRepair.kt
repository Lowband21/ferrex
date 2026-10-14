package com.ferrex.android.core.di

import com.ferrex.android.core.playback.receiver.ReceiverQueueBoundaryRequest
import com.ferrex.android.core.playback.receiver.validateBoundaryMetadataRetiredFacts
import com.ferrex.android.core.companion.wire.RetiredQueueBoundaryFacts

/** A committed readback repairs the original force; it never recaptures a newer retirement receipt. */
internal suspend fun repairOriginalBoundaryRetirement(
    original: ReceiverQueueBoundaryRequest,
    readback: RetiredQueueBoundaryFacts?,
    forceFact: suspend (RetiredQueueBoundaryFacts) -> Boolean,
    forceOriginal: suspend () -> Boolean,
    retryOriginal: suspend (String) -> RetiredQueueBoundaryFacts?,
): Boolean {
    val body = original.retirementJson ?: return false
    if (original.retirementReceiptJson == null) return false
    fun matches(fact: RetiredQueueBoundaryFacts) = runCatching {
        validateBoundaryMetadataRetiredFacts(original, fact)
    }.isSuccess
    if (readback != null && matches(readback)) return forceFact(readback)
    if (!forceOriginal()) return false
    val reply = retryOriginal(body) ?: return false
    return matches(reply) && forceFact(reply)
}
