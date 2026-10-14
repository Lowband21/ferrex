package com.ferrex.android.core.browse

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class CollectionBrowseStagingTest {
    private class Transport(var binding: LibraryIndexBinding) : LibraryIndexTransport {
        var reads = 0
        override fun isCurrent(binding: LibraryIndexBinding) = this.binding == binding
        override suspend fun capabilities(binding: LibraryIndexBinding) = error("Staging must use the existing collection reader")
        override suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogResponse> {
            reads++; return LibraryIndexResult.Failure("Unexpected scoped read")
        }
    }
    @Test fun collectionStagesWithAllScopeCapabilitiesWithoutLibraryOrRequestOwner() = runBlocking {
        val binding = indexBinding(); val transport = Transport(binding)
        val controls = LibraryBrowseControls.forCollection(transport)
        val display = CollectionBrowseDisplayScope(INDEX_SERVER, "Collection fixture", null)
        controls.bindCollection(binding, display)
        assertNull(controls.state.value.library); assertFalse(controls.state.value.canApply)
        val cap = indexCapabilities().copy(library_scoped_indices_v1 = false)
        assertTrue(controls.adoptCollectionCapabilities(binding, display, controls.state.value.generation, cap))
        assertTrue(controls.state.value.canApply) // Saved order has not applied a scalar query yet.
        assertTrue(controls.state.value.allowedSortFields.isNotEmpty())
        controls.apply(); assertEquals(0, transport.reads)
        controls.editInput(BrowseInputField.YearMin, "unfinished")
        assertFalse(controls.state.value.canApply)
        assertTrue(controls.cancelCollectionDraft(binding, display)); assertTrue(controls.state.value.inputErrors.isEmpty())
        assertTrue(controls.adoptCollectionApplied(binding, display, LibraryBrowseQuery()))
        assertFalse(controls.state.value.canApply)
        assertNull(controls.state.value.order); assertEquals(0, transport.reads)
        controls.close()
    }
    @Test fun lateCapabilityAndApplyCannotCrossEditorVisitOrContentBinding() {
        val binding = indexBinding(); val transport = Transport(binding)
        val controls = LibraryBrowseControls.forCollection(transport)
        val display = CollectionBrowseDisplayScope(INDEX_SERVER, "Collection fixture", BrowseMediaType.Movie)
        controls.bindCollection(binding, display); val visit = controls.state.value.generation
        controls.bindCollection(binding, display)
        assertFalse(controls.adoptCollectionCapabilities(binding, display, visit, indexCapabilities()))
        assertNull(controls.state.value.capabilities)
        val replacement = binding.copy(route = binding.route.copy(grantKey = "new-grant", epoch = 2))
        transport.binding = replacement
        assertFalse(controls.adoptCollectionCapabilities(binding, display, controls.state.value.generation, indexCapabilities()))
        assertFalse(controls.adoptCollectionApplied(binding, display, LibraryBrowseQuery()))
        controls.bindCollection(replacement, display)
        assertTrue(controls.adoptCollectionCapabilities(replacement, display, controls.state.value.generation, indexCapabilities()))
        assertTrue(controls.state.value.canApply)
    }
}
