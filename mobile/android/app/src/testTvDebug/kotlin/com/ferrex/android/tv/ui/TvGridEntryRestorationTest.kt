package com.ferrex.android.tv.ui

import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import com.ferrex.android.core.browse.LibraryRecoveryActionKeys
import com.ferrex.android.core.tvfocus.TvFocusKey
import com.ferrex.android.core.tvfocus.TvFocusRestoreState
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.observeNavigationKey
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class TvGridEntryRestorationTest {
    private val screen = TvGridFocusPolicy.SCREEN_GRID
    private val cards = TvGridFocusPolicy.SURFACE_CARDS
    private val toolbar = TvGridFocusPolicy.SURFACE_TOP_CONTROLS

    @Test fun automaticToolbarFocusCannotCancelDelayedInitialCellAttachment() = runTest {
        val restorer = TvFocusRestorer(screen)
        val owner = restorer.beginEntry()
        val key = TvFocusKey(screen, cards, "first-card")
        assertEquals(cards, TvGridFocusPolicy.preferredSurface(restorer.restorationState.lastTarget(screen), true))
        assertSame(owner, restorer.expectGridFocus(key))
        val node = CompletableDeferred<String>()
        val focused = mutableListOf<String>()
        val waiter = launch {
            awaitTvGridFocus(0, { restorer.acceptsGridFocus(owner, key) }, { true }, {},
                { node.await() }, {}, {
                    focused += it
                    restorer.record(cards, key.item)
                })
        }
        runCurrent()
        restorer.record(toolbar, "media-type")
        assertEquals(toolbar, restorer.state.lastTarget(screen)?.surface)
        assertEquals(cards, TvGridFocusPolicy.preferredSurface(restorer.restorationState.lastTarget(screen), true))
        assertTrue(focused.isEmpty())
        assertTrue(waiter.isActive)
        node.complete("first-card-node")
        runCurrent()
        assertEquals(listOf("first-card-node"), focused)
        assertEquals(key, restorer.state.lastTarget(screen))
        assertFalse(restorer.gridRestorationPending)
        assertNull(restorer.expectGridFocus(key)) // A completed entry cannot request focus again.
    }

    @Test fun backRestoresOffscreenDuplicatePlayOccurrenceAfterScrollAndExactNodeAttachment() = runTest {
        val screen = "collection:inspection:visit-a:Wide"
        val key = TvFocusKey(screen, cards, "movie:8123#2:play")
        val restorer = TvFocusRestorer(screen, TvFocusRestoreState().record(key))
        val owner = restorer.beginEntry()
        val target = restorer.restorationState.rememberedTarget(screen, cards)!!
        restorer.expectGridFocus(target)
        val registry = MutableStateFlow(mapOf("movie:8123#1:play" to "wrong-occurrence-node"))
        val frames = CompletableDeferred<Unit>()
        val scrolled = mutableListOf<Int>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(910, { restorer.acceptsGridFocus(owner, target) }, { false }, { scrolled += it },
                { registry.first { target.item in it }.getValue(target.item) }, { frames.await() }, {
                    focused += it
                    restorer.record(cards, target.item)
                })
        }
        runCurrent()
        assertEquals(listOf(910), scrolled)
        restorer.record("collection-view", "wide")
        assertEquals(key, restorer.restorationState.lastTarget(screen))
        registry.value = registry.value + ("movie:8123#2" to "details-node")
        runCurrent()
        assertTrue(focused.isEmpty())
        registry.value = registry.value + (target.item to "exact-play-node")
        runCurrent()
        assertTrue(focused.isEmpty()) // Attachment alone is insufficient; await the layout frame.
        frames.complete(Unit)
        runCurrent()
        assertEquals(listOf("exact-play-node"), focused)
        assertEquals(key, restorer.state.lastTarget(screen))
        assertFalse(restorer.gridRestorationPending)
    }

    @Test fun explicitDpadNavigationCancelsBeforeCellAttachmentAndCannotRearm() = runTest {
        val key = TvFocusKey(screen, cards, "late-card")
        val restorer = TvFocusRestorer(screen, TvFocusRestoreState().record(key))
        val owner = restorer.beginEntry()
        restorer.expectGridFocus(key)
        val node = CompletableDeferred<String>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(910, { restorer.acceptsGridFocus(owner, key) }, { true }, {},
                { node.await() }, {}, { focused += it })
        }
        runCurrent()
        restorer.record(toolbar, "library")
        restorer.observeNavigationKey(Key.DirectionRight, KeyEventType.KeyDown)
        node.complete("late-node")
        runCurrent()
        assertTrue(focused.isEmpty())
        assertEquals(toolbar, restorer.restorationState.lastTarget(screen)?.surface)
        assertFalse(restorer.gridRestorationPending)
        assertNull(restorer.expectGridFocus(key))
    }

    @Test fun explicitNavigationBetweenAttachmentAndFrameCannotStealFocus() = runTest {
        val key = TvFocusKey(screen, cards, "late-card")
        val restorer = TvFocusRestorer(screen, TvFocusRestoreState().record(key))
        val owner = restorer.beginEntry()
        restorer.expectGridFocus(key)
        val frames = CompletableDeferred<Unit>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(910, { restorer.acceptsGridFocus(owner, key) }, { true }, {},
                { "attached-node" }, { frames.await() }, { focused += it })
        }
        runCurrent()
        restorer.observeNavigationKey(Key.DirectionDown, KeyEventType.KeyDown)
        frames.complete(Unit)
        runCurrent()
        assertTrue(focused.isEmpty())
        assertFalse(restorer.acceptsGridFocus(owner, key))
    }

    @Test fun disposedEntryCannotCompleteOrCancelItsReplacement() = runTest {
        val key = TvFocusKey(screen, cards, "late-card")
        val restorer = TvFocusRestorer(screen, TvFocusRestoreState().record(key))
        val old = restorer.beginEntry()
        restorer.expectGridFocus(key)
        val frames = CompletableDeferred<Unit>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(910, { restorer.acceptsGridFocus(old, key) }, { true }, {},
                { "old-node" }, { frames.await() }, { focused += it })
        }
        runCurrent()
        val current = restorer.beginEntry()
        restorer.expectGridFocus(key)
        restorer.endEntry(old)
        frames.complete(Unit)
        runCurrent()
        assertTrue(focused.isEmpty())
        assertTrue(restorer.acceptsGridFocus(current, key))
        restorer.record(cards, key.item)
        assertFalse(restorer.gridRestorationPending)
    }

    @Test fun directoryHistoryAndNonNavigationKeysDoNotSelectAGridTarget() {
        val screen = "collection:preview:collection-a:Wide"
        val directory = TvFocusKey(screen, "directory", "destination:collection-a")
        val restorer = TvFocusRestorer(screen, TvFocusRestoreState().record(directory))
        val owner = restorer.beginEntry()
        restorer.record("collection-view", "wide")
        restorer.observeNavigationKey(Key.DirectionDown, KeyEventType.KeyUp)
        restorer.observeNavigationKey(Key.VolumeUp, KeyEventType.KeyDown)
        assertEquals(directory, restorer.restorationState.lastTarget(screen))
        assertFalse(restorer.acceptsGridFocus(owner, TvFocusKey(screen, cards, "first-card")))
        assertTrue(restorer.gridRestorationPending)
        restorer.observeNavigationKey(Key.DirectionCenter, KeyEventType.KeyDown)
        assertFalse(restorer.gridRestorationPending)
        assertEquals("collection-view", restorer.restorationState.lastTarget(screen)?.surface)
    }

    @Test fun retryHydratesCardsThroughAttachmentAndFrameWithoutRearmingCancelledEntry() = runTest {
        val (restorer, owner) = retryFromFocusedEmptyActions()
        assertFalse(owner.pending)
        restorer.gridCardPresenceChanged(true)
        val recovery = restorer.pendingGridRecovery!!
        val key = TvFocusKey(screen, cards, "hydrated-first-card")
        assertEquals(LibraryRecoveryActionKeys.RetrySelected, recovery.source.item)
        assertNull(restorer.expectGridFocus(key))
        assertSame(recovery, restorer.expectRecoveryFocus(key))
        val node = CompletableDeferred<String>()
        val frame = CompletableDeferred<Unit>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(0, { restorer.acceptsRecoveryFocus(recovery, key) }, { true }, {},
                { node.await() }, { frame.await() }, {
                    focused += it
                    restorer.record(cards, key.item)
                })
        }
        runCurrent()
        // The empty group disposes and automatic toolbar focus may arrive before the lazy cell.
        restorer.observeEmptyActionsFocus(owner, false)
        restorer.record(toolbar, "media-type")
        assertEquals(cards, TvGridFocusPolicy.preferredSurface(restorer.restorationState.lastTarget(screen), true))
        assertTrue(focused.isEmpty())
        node.complete("hydrated-card-node")
        runCurrent()
        assertTrue(focused.isEmpty())
        frame.complete(Unit)
        runCurrent()
        assertEquals(listOf("hydrated-card-node"), focused)
        assertEquals(key, restorer.state.lastTarget(screen))
        assertFalse(owner.pending)
        assertFalse(restorer.gridRestorationPending)
        assertNull(restorer.pendingGridRecovery)
        assertNull(restorer.expectGridFocus(key))
        assertNull(restorer.expectRecoveryFocus(key))
    }

    @Test fun movingToToolbarBeforeHydrationDoesNotArmDisappearanceRecovery() {
        val (restorer, owner) = retryFromFocusedEmptyActions()
        restorer.observeNavigationKey(Key.DirectionUp, KeyEventType.KeyDown)
        restorer.observeEmptyActionsFocus(owner, false)
        restorer.record(toolbar, "library")
        restorer.gridCardPresenceChanged(true)
        assertNull(restorer.pendingGridRecovery)
        assertFalse(owner.pending)
        assertEquals(toolbar, restorer.restorationState.lastTarget(screen)?.surface)
        assertNull(restorer.expectRecoveryFocus(TvFocusKey(screen, cards, "hydrated-first-card")))
    }

    @Test fun movingToRootHeaderBeforeHydrationCannotRecoverFromStaleEmptyHistory() {
        val (restorer, owner) = retryFromFocusedEmptyActions()
        restorer.observeNavigationKey(Key.DirectionUp, KeyEventType.KeyDown)
        restorer.observeEmptyActionsFocus(owner, false)
        // The root header is outside this restorer; history alone still says empty actions.
        assertEquals(TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS, restorer.state.lastTarget(screen)?.surface)
        restorer.gridCardPresenceChanged(true)
        assertNull(restorer.pendingGridRecovery)
        assertFalse(restorer.gridRestorationPending)
    }

    @Test fun navigationBeforeRecoveryAttachmentRejectsTheLateCell() = runTest {
        val (restorer, owner) = retryFromFocusedEmptyActions()
        restorer.gridCardPresenceChanged(true)
        val key = TvFocusKey(screen, cards, "hydrated-first-card")
        val recovery = restorer.expectRecoveryFocus(key)!!
        val node = CompletableDeferred<String>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(0, { restorer.acceptsRecoveryFocus(recovery, key) }, { true }, {},
                { node.await() }, {}, { focused += it })
        }
        runCurrent()
        restorer.observeNavigationKey(Key.DirectionRight, KeyEventType.KeyDown)
        node.complete("late-hydrated-node")
        runCurrent()
        assertTrue(focused.isEmpty())
        assertFalse(owner.pending)
        assertNull(restorer.pendingGridRecovery)
        assertNull(restorer.expectRecoveryFocus(key))
    }

    @Test fun navigationBetweenRecoveryAttachmentAndFrameCannotStealFocus() = runTest {
        val (restorer, owner) = retryFromFocusedEmptyActions()
        restorer.gridCardPresenceChanged(true)
        val key = TvFocusKey(screen, cards, "hydrated-first-card")
        val recovery = restorer.expectRecoveryFocus(key)!!
        val frame = CompletableDeferred<Unit>()
        val focused = mutableListOf<String>()
        launch {
            awaitTvGridFocus(0, { restorer.acceptsRecoveryFocus(recovery, key) }, { true }, {},
                { "attached-hydrated-node" }, { frame.await() }, { focused += it })
        }
        runCurrent()
        restorer.observeNavigationKey(Key.DirectionUp, KeyEventType.KeyDown)
        restorer.record(toolbar, "media-type")
        frame.complete(Unit)
        runCurrent()
        assertTrue(focused.isEmpty())
        assertFalse(owner.pending)
        assertFalse(restorer.acceptsRecoveryFocus(recovery, key))
        assertEquals(toolbar, restorer.restorationState.lastTarget(screen)?.surface)
    }

    @Test fun oldEntryDisposalAndFocusCallbacksCannotForgeOrCancelReplacementRecovery() {
        val (restorer, old) = retryFromFocusedEmptyActions()
        restorer.gridCardPresenceChanged(true)
        val key = TvFocusKey(screen, cards, "hydrated-first-card")
        val oldRecovery = restorer.expectRecoveryFocus(key)!!
        val current = restorer.beginEntry()
        restorer.gridCardPresenceChanged(false)
        restorer.record(TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS, LibraryRecoveryActionKeys.RetrySelected)
        restorer.observeNavigationKey(Key.DirectionCenter, KeyEventType.KeyDown)
        restorer.observeEmptyActionsFocus(old, true)
        restorer.gridCardPresenceChanged(true)
        assertNull(restorer.pendingGridRecovery) // A stale focus callback cannot claim ownership.
        restorer.gridCardPresenceChanged(false)
        restorer.observeEmptyActionsFocus(current, true)
        restorer.endEntry(old)
        restorer.observeEmptyActionsFocus(old, false)
        restorer.gridCardPresenceChanged(true)
        val currentRecovery = restorer.expectRecoveryFocus(key)!!
        assertFalse(restorer.acceptsRecoveryFocus(oldRecovery, key))
        assertTrue(restorer.acceptsRecoveryFocus(currentRecovery, key))
        assertFalse(current.pending)
    }

    @Test fun blockedHydrationCannotArmOrResumeDisappearanceRecovery() {
        val (restorer, owner) = retryFromFocusedEmptyActions()
        restorer.gridCardPresenceChanged(true, allowed = false)
        restorer.gridCardPresenceChanged(true, allowed = true)
        assertNull(restorer.pendingGridRecovery)
        assertFalse(owner.pending)
    }

    private fun retryFromFocusedEmptyActions() = TvFocusRestorer(screen).let { restorer ->
        val owner = restorer.beginEntry()
        restorer.gridCardPresenceChanged(false)
        restorer.record(TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS, LibraryRecoveryActionKeys.RetrySelected)
        restorer.observeEmptyActionsFocus(owner, true)
        restorer.observeNavigationKey(Key.DirectionCenter, KeyEventType.KeyDown)
        restorer to owner
    }
}
