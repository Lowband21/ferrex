package com.ferrex.android.tv.ui

import android.app.Application
import android.os.Bundle
import androidx.compose.runtime.saveable.SaverScope
import com.ferrex.android.core.browse.*
import kotlinx.serialization.json.Json
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvBrowseEditorRetentionTest {
    private val saveScope = object : SaverScope { override fun canBeSaved(value: Any) = true }

    @Test fun restoredVisitRebindsTheExistingSelectionIncludingInvalidRawDraft() {
        val binding = indexBinding()
        val library = index039Library().library
        val visit = TvBrowseEditorVisit("visit", binding, library.id, HomeLibraryTab.Movies)
        val transport = FakeScopedIndexTransport(binding)
        var encoded: String? = null
        val controls = LibraryBrowseControls(transport, retain = { _, _, selection ->
            encoded = Json.encodeToString(LibraryBrowseSelection.serializer(), selection)
        })
        controls.bind(binding, library)
        controls.editDraft(controls.state.value.draft.copy(direction = BrowseSortDirection.Descending))
        controls.editInput(BrowseInputField.YearMin, "20x")
        val applied = controls.state.value.applied
        val saver = tvBrowseEditorVisitSaver("same-authority")
        val saved = with(saver) { saveScope.save(visit) }!!
        controls.close()

        val restored = saver.restore(Bundle(saved))!!
        assertTrue(restored.matches(binding, library.id, HomeLibraryTab.Movies))
        val next = LibraryBrowseControls(transport)
        try {
            next.bind(binding, library, Json.decodeFromString(LibraryBrowseSelection.serializer(), encoded!!))
            assertEquals(applied, next.state.value.applied)
            assertEquals(BrowseSortDirection.Descending, next.state.value.draft.direction)
            assertEquals("20x", next.state.value.inputs.yearMin)
            assertTrue(BrowseInputField.YearMin in next.state.value.inputErrors)
            assertFalse(next.state.value.canApply)
        } finally { next.close() }
    }

    @Test fun savedVisitCannotBeAdoptedByAnotherAuthorityLibraryOrTab() {
        val binding = indexBinding()
        val visit = TvBrowseEditorVisit("visit", binding, INDEX039_LIBRARY, HomeLibraryTab.Movies)
        val saver = tvBrowseEditorVisitSaver("original")
        val saved = with(saver) { saveScope.save(visit) }!!
        assertNull(tvBrowseEditorVisitSaver("new-account-or-grant").restore(saved))
        val restored = saver.restore(saved)!!
        val changed = listOf(
            indexBinding(account = INDEX_SERVER),
            indexBinding(login = "new-login"),
            binding.copy(route = binding.route.copy(epoch = binding.route.epoch + 1)),
            binding.copy(policy = binding.policy + 1),
            binding.copy(corpus = binding.corpus + 1),
        )
        changed.forEach { assertFalse(restored.matches(it, INDEX039_LIBRARY, HomeLibraryTab.Movies)) }
        assertFalse(restored.matches(binding, "other-library", HomeLibraryTab.Movies))
        assertFalse(restored.matches(binding, INDEX039_LIBRARY, HomeLibraryTab.Series))
        assertNull(saver.restore(Bundle(saved).apply { putString("library", "not-permitted") }))
    }
}
