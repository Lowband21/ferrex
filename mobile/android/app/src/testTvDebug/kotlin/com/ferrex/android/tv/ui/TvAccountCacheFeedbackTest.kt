package com.ferrex.android.tv.ui

import com.ferrex.android.core.contentaccess.beginSession
import com.ferrex.android.core.library.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

class TvAccountCacheFeedbackTest {
    private fun context() = TvAccountCacheContext(ServerCacheScope.from("http://ferrex.local", "user"),
        "session", "Movies", "library", "QA library", Any())

    private fun attachedOwner(context: TvAccountCacheContext) = TvAccountCacheFeedbackOwner().apply { attach(context.visit, context) }

    @Test fun pendingActionRejectsDuplicatesAndWaitsForItsActualResult() = runTest {
        val context = context()
        val owner = attachedOwner(context)
        val result = CompletableDeferred<LibraryRepositoryState>()
        var calls = 0
        val first = owner.start(context.visit, this, TvAccountCacheAction.Refresh, context, { context }) {
            calls++
            context.refreshReadback(result.await())
        }!!
        assertEquals(TvAccountCachePhase.Pending, owner.status?.outcome?.phase)
        assertNull(owner.start(context.visit, this, TvAccountCacheAction.ClearAll, context, { context }) { error("duplicate") })
        assertEquals(1, calls)
        result.complete(LibraryRepositoryState(scope = context.scope, selectedLibraryId = context.libraryId,
            freshness = LibraryFreshness.Fresh(3, 123)))
        first.join()
        assertEquals(TvAccountCachePhase.Completed, owner.status?.outcome?.phase)
        assertEquals(TvAccountCacheAction.Refresh, owner.status?.action)
        assertEquals(1, calls)
    }

    @Test fun lateReadbackCannotPublishIntoAChangedVisitSelectionSessionOrScope() = runTest {
        val original = context()
        val replacements = listOf(original.copy(visit = Any()), original.copy(libraryId = "other"),
            original.copy(sessionKey = "replacement"), original.copy(tab = "Series"),
            original.copy(scope = ServerCacheScope.from("http://other.local", "user")))
        for (replacement in replacements) {
            var current = original
            val owner = attachedOwner(original)
            val ready = CompletableDeferred<Unit>()
            val job = owner.start(original.visit, this, TvAccountCacheAction.Refresh, original, { current }) {
                ready.await()
                TvAccountCacheOutcome(TvAccountCachePhase.Completed, "old result")
            }!!
            current = replacement
            ready.complete(Unit)
            job.join()
            assertNull(owner.status)
        }
    }

    @Test fun cancellationRethrowsAndOldCompletionCannotReplaceANewerRequest() = runTest {
        val context = context()
        val owner = attachedOwner(context)
        val ready = CompletableDeferred<Unit>()
        val cancelled = owner.start(context.visit, this, TvAccountCacheAction.Refresh, context, { context }) {
            ready.await()
            TvAccountCacheOutcome(TvAccountCachePhase.Completed, "old result")
        }!!
        cancelled.cancelAndJoin()
        assertTrue(cancelled.isCancelled)
        assertEquals(TvAccountCachePhase.Interrupted, owner.status?.outcome?.phase)
        owner.start(context.visit, this, TvAccountCacheAction.ClearSelected, context, { context }) {
            context.clearReadback(TvAccountCacheAction.ClearSelected,
                CacheClearReadback(context.scope, context.libraryId, checkedTargets = 1))
        }!!.join()
        ready.complete(Unit)
        assertEquals(TvAccountCacheAction.ClearSelected, owner.status?.action)
        assertEquals(TvAccountCachePhase.Completed, owner.status?.outcome?.phase)
        val pending = owner.start(context.visit, this, TvAccountCacheAction.Refresh, context, { context }) { CompletableDeferred<TvAccountCacheOutcome>().await() }!!
        owner.close()
        pending.join()
        assertTrue(pending.isCancelled)
        assertNull(owner.status)
        assertNull(TvAccountCacheFeedbackOwner().status) // A recreated view never replays a pending action.
    }

    @Test fun refreshKeepsErrorsOfflineAndIncompleteResultsInsteadOfReportingSuccess() = runTest {
        val context = context()
        val cases = listOf(
            LibraryFreshness.ErrorRetryable("offline error", RetryClassification.Retryable) to TvAccountCachePhase.Failed,
            LibraryFreshness.StaleOffline("cached offline", 2, null) to TvAccountCachePhase.Partial,
            LibraryFreshness.SeriesCacheIncomplete("one bundle missing", 1, 2, listOf("missing"), 1, RetryClassification.Retryable) to TvAccountCachePhase.Partial,
            LibraryFreshness.CorruptRebuilding("corrupt data", 1) to TvAccountCachePhase.Partial,
            LibraryFreshness.Syncing to TvAccountCachePhase.Partial,
            LibraryFreshness.Empty to TvAccountCachePhase.Completed,
        )
        val owner = attachedOwner(context)
        for ((freshness, phase) in cases) {
            owner.start(context.visit, this, TvAccountCacheAction.Refresh, context, { context }) {
                context.refreshReadback(LibraryRepositoryState(scope = context.scope, selectedLibraryId = context.libraryId, freshness = freshness))
            }!!.join()
            assertEquals(phase, owner.status?.outcome?.phase)
        }
        assertEquals(TvAccountCachePhase.Unavailable, context.refreshReadback(LibraryRepositoryState()).phase)
        owner.start(context.visit, this, TvAccountCacheAction.Refresh, context, { context }) { throw java.io.IOException("private filesystem detail") }!!.join()
        assertEquals(TvAccountCachePhase.Failed, owner.status?.outcome?.phase)
        assertFalse(owner.status!!.outcome.message.contains("private filesystem detail"))
    }

    @Test fun clearNeedsCheckedMatchingTargetsAndCannotCompleteAPartialOrRejectedResult() = runTest {
        val context = context()
        val owner = attachedOwner(context)
        val cases = listOf(
            CacheClearReadback(context.scope, context.libraryId, checkedTargets = 2, remainingTargets = 1) to TvAccountCachePhase.Partial,
            CacheClearReadback(context.scope, context.libraryId, rejected = true) to TvAccountCachePhase.Unavailable,
            CacheClearReadback(context.scope, "different", checkedTargets = 1) to TvAccountCachePhase.Unavailable,
            CacheClearReadback(context.scope, context.libraryId) to TvAccountCachePhase.Partial,
        )
        for ((readback, phase) in cases) {
            owner.start(context.visit, this, TvAccountCacheAction.ClearSelected, context, { context }) {
                context.clearReadback(TvAccountCacheAction.ClearSelected, readback)
            }!!.join()
            assertEquals(phase, owner.status?.outcome?.phase)
        }
    }

    @Test fun allCacheReadbackSurvivesItsOwnSelectedMetadataEvictionButNotANewVisit() = runTest {
        val context = context()
        var current = context
        val owner = attachedOwner(context)
        owner.start(context.visit, this, TvAccountCacheAction.ClearAll, context, { current }) {
            current = context.copy(libraryId = null, libraryName = null)
            owner.observed(context.visit, current)
            context.clearReadback(TvAccountCacheAction.ClearAll, CacheClearReadback(context.scope, checkedTargets = 2))
        }!!.join()
        assertEquals(TvAccountCachePhase.Completed, owner.status?.outcome?.phase)
        assertTrue(owner.status!!.message.contains("this server and account"))
        owner.observed(context.visit, current.copy(visit = Any()))
        assertNull(owner.status)
    }

    @Test fun confirmedConfigurationHandoffKeepsDisplayButNormalReentryRetiresIt() = runTest {
        val original = context()
        val owner = attachedOwner(original)
        owner.start(original.visit, this, TvAccountCacheAction.Refresh, original, { original }) {
            original.refreshReadback(LibraryRepositoryState(original.scope, selectedLibraryId = original.libraryId,
                freshness = LibraryFreshness.Empty))
        }!!.join()
        val confirmed = owner.status!!.outcome
        owner.detach(original.visit, original, changingConfiguration = true)
        val recreated = original.copy(visit = Any(), libraryName = null) // Same intended ID, metadata may remount later.
        owner.attach(recreated.visit, recreated)
        assertEquals(confirmed, owner.visibleStatus(recreated)?.outcome)
        assertTrue(owner.visibleStatus(recreated)!!.retained)
        assertNull(owner.visibleStatus(original))
        assertNull(owner.start(original.visit, this, TvAccountCacheAction.Refresh, original, { original }) { error("stale attachment") })
        owner.detach(original.visit, original, changingConfiguration = false) // A stale destroy cannot close the replacement.
        assertEquals(confirmed, owner.visibleStatus(recreated)?.outcome)
        owner.detach(recreated.visit, recreated, changingConfiguration = false)
        val returned = recreated.copy(visit = Any())
        owner.attach(returned.visit, returned)
        assertNull(owner.visibleStatus(returned))
    }

    @Test fun pendingConfigurationLossInterruptsWithoutReplayAndLateWorkCannotAffectReplacement() = runTest {
        val original = context()
        var current = original
        val owner = attachedOwner(original)
        val oldReady = CompletableDeferred<Unit>()
        var calls = 0
        val old = owner.start(original.visit, this, TvAccountCacheAction.Refresh, original, { current }) {
            calls++
            withContext(NonCancellable) { oldReady.await() }
            TvAccountCacheOutcome(TvAccountCachePhase.Completed, "late old result")
        }!!
        owner.detach(original.visit, original, changingConfiguration = true)
        current = original.copy(visit = Any())
        owner.attach(current.visit, current)
        assertEquals(1, calls)
        assertEquals(TvAccountCachePhase.Interrupted, owner.visibleStatus(current)?.outcome?.phase)
        assertFalse(owner.visibleStatus(current)!!.pending)
        val newReady = CompletableDeferred<Unit>()
        val replacement = owner.start(current.visit, this, TvAccountCacheAction.Refresh, current, { current }) {
            calls++
            newReady.await()
            TvAccountCacheOutcome(TvAccountCachePhase.Completed, "replacement result")
        }!!
        oldReady.complete(Unit)
        old.join()
        assertTrue(old.isCancelled)
        assertTrue(owner.visibleStatus(current)!!.pending)
        owner.detach(original.visit, original, changingConfiguration = true)
        owner.observed(original.visit, null)
        assertTrue(owner.visibleStatus(current)!!.pending)
        newReady.complete(Unit)
        replacement.join()
        assertEquals(2, calls) // Only the two explicit requests; no recreation launch.
        assertEquals("replacement result", owner.visibleStatus(current)?.outcome?.message)
    }

    @Test fun configurationHandoffRejectsChangedAuthoritySessionOrSelectedTargetAndIsConsumedOnce() = runTest {
        val original = context()
        // A new lifecycle epoch for the same account and server (D6).
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.beginSession(original.scope.canonicalServerUrl, original.scope.userId)
        val newEpoch = ServerCacheScope.from(original.scope.canonicalServerUrl, original.scope.userId)
        val replacements = listOf(
            original.copy(scope = ServerCacheScope.from("http://other.local", "user")),
            original.copy(scope = ServerCacheScope.from("http://ferrex.local", "other-user")),
            original.copy(scope = newEpoch), original.copy(sessionKey = "another-session"),
            original.copy(libraryId = "another-library"), original.copy(tab = "Series"),
        )
        for (replacement in replacements) {
            val owner = attachedOwner(original)
            owner.start(original.visit, this, TvAccountCacheAction.Refresh, original, { original }) {
                TvAccountCacheOutcome(TvAccountCachePhase.Completed, "confirmed")
            }!!.join()
            owner.detach(original.visit, original, changingConfiguration = true)
            val next = replacement.copy(visit = Any())
            owner.attach(next.visit, next)
            assertNull(owner.visibleStatus(next))
            val back = original.copy(visit = Any())
            owner.attach(back.visit, back) // Rejected handoff cannot be resurrected later.
            assertNull(owner.visibleStatus(back))
        }
    }

    @Test fun existingNoSelectionRefreshCanReadBackItsLibraryListWithoutChoosingAnotherTarget() = runTest {
        val context = context().copy(libraryId = null, libraryName = null)
        var current = context
        val owner = attachedOwner(context)
        owner.start(context.visit, this, TvAccountCacheAction.Refresh, context, { current }) {
            current = context.copy(libraryId = "server-default", libraryName = "Server default")
            owner.observed(context.visit, current)
            context.refreshReadback(LibraryRepositoryState(context.scope,
                libraries = listOf(LibraryInfo("server-default", "Server default", LibraryKind.Movies)),
                selectedLibraryId = "server-default", freshness = LibraryFreshness.Empty))
        }!!.join()
        assertEquals(TvAccountCachePhase.Partial, owner.status?.outcome?.phase)
        assertFalse(owner.status!!.pending)
    }
}
