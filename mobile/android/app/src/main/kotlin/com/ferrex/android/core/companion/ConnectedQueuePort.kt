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
        // QueueSnapshot does not contain a playback fence. Bracket its read with an actual same-snapshot
        // status check rather than attaching a caller's earlier context to uncorrelated queue facts.
        val after = (client.state(grant) as? CompanionHttpResult.Success)?.value ?: return null
        if (after.expected() != snapshot.expected() || !client.isCurrent()) return null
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
