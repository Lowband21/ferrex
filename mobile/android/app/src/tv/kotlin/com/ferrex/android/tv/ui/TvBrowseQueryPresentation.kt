package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.browse.ResolvedLibraryQueryIndex

internal data class TvBrowseEditorVisit(val key: String, val binding: LibraryIndexBinding?, val libraryId: String,
    val tab: HomeLibraryTab)

/** Root-controlled modal and admitted query; the grid owns only its composed focus requesters. */
internal data class TvBrowseQueryPresentation(
    val state: LibraryBrowseControlsState,
    val admittedOrder: ResolvedLibraryQueryIndex?,
    val open: Boolean,
    val sessionKey: String,
    val callbacks: LibraryBrowseControlsCallbacks,
    val onOpen: () -> Unit,
    val restoreOpener: Boolean,
    val onOpenerRestored: () -> Unit,
) {
    val currentOrder get() = admittedOrder?.takeIf {
        !state.loading && it === state.order && it.query == state.applied && it.library.id == state.library?.id
    }
}
