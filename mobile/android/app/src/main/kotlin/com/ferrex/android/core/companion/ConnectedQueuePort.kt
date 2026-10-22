package com.ferrex.android.core.companion

import com.ferrex.android.core.companion.wire.*

fun interface CompanionQueueDisplayCache { fun title(target: StartTarget): String? }
/** Stateless typed GET adapter; Runtime/server alone own queue EOF/continuation execution. */
class ConnectedQueuePort(private val client: ConnectedCompanionClient,
    private val display: CompanionQueueDisplayCache = CompanionQueueDisplayCache { null }) : CompanionQueuePort {
    override suspend fun read(grant: ConnectedGrant, snapshot: ReceiverSnapshot): CompanionQueueFacts? {
        val facts = (client.queue(grant) as? CompanionHttpResult.Success)?.value ?: return null
        val returnTarget = if (facts.entries.isEmpty() && facts.continuation in setOf(ContextKind.FiniteChannel, ContextKind.PersonalChannel))
            (client.queueReturnTarget(grant) as? CompanionHttpResult.Success)?.value?.takeIf {
                it.queueRevision == facts.revision && it.target.contextKind() == facts.continuation && it.retiredQueue == null
            } else null
        // QueueSnapshot has no native fence. Correlate the later actual observation, preserving
        // the original snapshot/cursor rather than rebasing it onto a newer freshness attestation.
        val read = (client.playback(grant) as? CompanionHttpResult.Success)?.value ?: return null
        val after = read.observation ?: return null
        val stamped = client.nativeObservationAvailable()
        if (after.sequence < snapshot.sequence || !snapshot.sameCommandObservation(after, stamped) || !client.isCurrent()) return null
        if (read.session != null && read.session.queueRevision != facts.revision) return null
        if (!client.isCurrent()) return null
        return CompanionQueueFacts(snapshot.expected(), facts.revision, facts.entries.map { entry ->
            val unavailable = entry.entryId in facts.unavailableEntryIds
            CompanionOneOff(entry.entryId.value, if (unavailable) "Unavailable item" else display.title(entry.target) ?: when ((entry.target as StartTarget.OrdinaryMedia).mediaId.kind) {
                MediaId.Kind.Movie -> "Movie"; else -> "Episode"
            }, available = !unavailable)
        }, facts.continuation?.let { when (it) {
            ContextKind.Ordinary -> CompanionContinuation.Ordinary; ContextKind.FiniteChannel -> CompanionContinuation.FiniteChannel; ContextKind.PersonalChannel -> CompanionContinuation.PersonalChannel
        } }, facts.boundaryPending, facts, returnTarget, grant.grantId, grant.revision)
    }
}
