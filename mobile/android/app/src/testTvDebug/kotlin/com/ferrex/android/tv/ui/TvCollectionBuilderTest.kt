package com.ferrex.android.tv.ui

import android.app.Application
import android.view.KeyEvent
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.connection.SaveServer
import com.ferrex.android.ui.home.builderLabel
import com.ferrex.android.ui.home.builderSummary
import androidx.compose.runtime.*
import com.ferrex.android.core.search.*
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.search.TvCollectionBuilder
import com.ferrex.android.tv.ui.search.TvSearchPanel
import com.ferrex.android.tv.ui.search.tvSearchPresentation
import com.ferrex.android.ui.search.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-mdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvCollectionBuilderTest {
    @Test fun directoryShowsPendingBuildAndOpensRecoveryWithoutRunningAnotherRequest() {
        var opened by mutableStateOf(false)
        var builds = 0
        val draft = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, { builds++ }, {}, {}, {}, {}))
        BuilderScreen(tv = true) {
            CompositionLocalProvider(LocalSelectedBackground provides true) {
                val jobs = rememberCoroutineScope()
                val controller = remember { CollectionSaveController(SaveServer(), jobs) }
                val directory = remember { TvFocusRestorer("collections") }
                if (opened) TvCollectionBuilder(draft, remember { TvFocusRestorer("builder") }, PaddingValues()) { opened = false }
                else TvCollectionsScreen(controller.state.collectAsState().value, controller, emptyMap(), null, draft.artwork.scope,
                    directory, rememberLazyGridState(), { _, _ -> }, {}, {}, { null }, PaddingValues(),
                    builderLabel = draft.builderLabel, builderSummary = draft.builderSummary, onBuild = { opened = true })
            }
        }.use { screen ->
            screen.capture("tv-collections")
            screen.tap(draft.builderLabel)
            assertTrue(screen.displays("Check again"))
            assertEquals(0, builds)
            screen.tap("Back to collections")
            assertTrue(screen.displays(draft.builderLabel))
        }
    }

    @Test fun libraryInputAndTabsWorkWithoutAnyBuilderActions() {
        var query = ""
        var tab = PhoneSearchResultTab.Series
        var cleared = false
        var builds = 0
        val original = builderScreenPresentation(PhoneSearchActions({ query = it }, { tab = it }, {},
            { cleared = true }, {}, {}, { builds++ }, {}, {}, {}, {}))
        val search = original.episodeMatches()
        BuilderScreen(tv = true) {
            CompositionLocalProvider(LocalSelectedBackground provides true) {
                TvSearchPanel(tvSearchPresentation(search), remember { TvFocusRestorer("search") }, {}, PaddingValues())
            }
        }.use { screen ->
            screen.capture("tv-search")
            assertFalse(screen.displays("Build draft"))
            assertFalse(screen.displays("Resume draft"))
            screen.type("harbour")
            assertEquals("harbour", query)
            assertTrue(screen.displays("Series · 1"))
            screen.tap("Movies")
            assertEquals(PhoneSearchResultTab.Movies, tab)
            screen.tap("Clear")
            assertTrue(cleared)
            assertEquals(0, builds)
        }
    }

    @Test
    @Config(qualifiers = "w960dp-h540dp-land-xhdpi")
    fun remoteCanRecoverADraftWithoutAccidentallySettingItAside() {
        var checks = 0
        var paused = 0
        val original = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {},
            onCheckDiscovery = { checks++ }, onSetAsideDraft = { paused++ }))
        var draft by mutableStateOf(original)
        RenderedScreen {
            FerrexTheme(tv = true) {
                CompositionLocalProvider(LocalSelectedBackground provides true) {
                    TvCollectionBuilder(draft, remember { TvFocusRestorer("builder") }, PaddingValues()) {}
                }
            }
        }.use { screen ->
            fun expectFocus(label: String) {
                val actual = screen.focused()
                assertTrue("Expected $label, found $actual", actual?.contains(label) == true)
            }
            expectFocus("Check again")
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, checks)
            screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
            expectFocus("Set aside")
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            expectFocus("Go back")
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(0, paused)
            expectFocus("Set aside")
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_DPAD_UP)
            expectFocus("Confirm set aside")
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(1, paused)
            draft = original.reviewing()
            screen.settle()
            expectFocus("Review & save")
            screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
            expectFocus("The Harbour at Dusk")
            screen.press(KeyEvent.KEYCODE_DPAD_LEFT)
            expectFocus("Review & save")
        }
    }

    @Test fun checkingAnUnconfirmedSaveStaysAvailableAndSettingAsideRequiresASecondAction() {
        var checked = 0
        var paused = 0
        var cancelled = 0
        var saves = 0
        var reviews = 0
        var submitted = 0
        val original = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, { cancelled++ }, {}, {}, {},
            onCheckDiscovery = { checked++ }, onSetAsideDraft = { paused++ }, onCheckProposalSave = { saves++ },
            onReviewSave = { reviews++ }, onSaveProposal = { submitted++ }))
        var draft by mutableStateOf(original)
        BuilderScreen(tv = true) {
            CompositionLocalProvider(LocalSelectedBackground provides true) {
                TvCollectionBuilder(draft, remember { TvFocusRestorer("builder") }, PaddingValues()) {}
            }
        }.use { screen ->
            screen.capture("tv-blocked")
            screen.tap("Check again")
            assertEquals(1, checked)
            screen.tap("Set aside")
            assertEquals(0, paused)
            screen.tap("Go back")
            assertEquals(0, paused)
            screen.tap("Set aside")
            screen.tap("Confirm set aside")
            assertEquals(1, paused)
            draft = original.building()
            screen.capture("tv-running")
            assertTrue(screen.displays("Library review"))
            screen.tap("Cancel build")
            assertEquals(1, cancelled)
            draft = original.copy(proposalSave = PhoneDiscoveryCollectionSaveState(
                busy = true, canCheckPending = true, message = "Save unconfirmed."))
            screen.tap("Check save")
            assertEquals(1, saves)
            assertEquals(1, checked)
            draft = original.reviewing()
            screen.capture("tv-review")
            screen.tap("Review & save")
            assertEquals(1, reviews)
            assertEquals(0, submitted)
            draft = original.reviewing("Seaside mysteries")
            screen.capture("tv-save")
            screen.tap("Save collection")
            assertEquals(1, submitted)
            draft = original.copy(state = original.state.copy(mode = PhoneSearchMode.CollectionIdea, query = "",
                review = DiscoveryReviewState(phase = DiscoveryReviewPhase.Ready)))
            screen.capture("tv-idea")
            assertTrue(screen.displays("Build draft"))
            // While availability is being checked, the previous review cannot
            // accept D-pad edits or show a cancellation for the new idea.
            val editing = original.reviewing()
            draft = editing.copy(state = editing.state.copy(mode = PhoneSearchMode.CollectionIdea,
                query = "City lights", review = editing.state.review!!.copy(busy = true, message = "Checking builder availability…")))
            assertTrue(screen.displays("Checking builder availability…"))
            assertTrue(screen.displays("City lights"))
            assertFalse(screen.displays("Build draft"))
            assertFalse(screen.displays("Cancel build"))
        }
    }
}
