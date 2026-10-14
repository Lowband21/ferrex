package com.ferrex.android.ui.home

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import kotlinx.coroutines.flow.first

/** One cache admission per concrete library/authority entry, independent of Details visibility. */
@Composable
internal fun RememberBrowseMovieCacheEntry(
    repository: Any?,
    binding: LibraryIndexBinding?,
    library: LibraryInfo?,
    visible: Boolean,
    online: Boolean,
    cacheReady: Boolean,
    synchronize: suspend () -> Unit,
) {
    val liveVisible by rememberUpdatedState(visible)
    val liveOnline by rememberUpdatedState(online)
    val liveCacheReady by rememberUpdatedState(cacheReady)
    val liveSynchronize by rememberUpdatedState(synchronize)
    LaunchedEffect(repository, binding, library?.id, library?.kind) {
        if (repository == null || binding == null || library?.kind != LibraryKind.Movies ||
            library.id !in binding.route.permittedLibraries) return@LaunchedEffect
        snapshotFlow { liveVisible && liveOnline }.first { it }
        // A retained current cache lets the query owner reuse its admitted result on ordinary Back.
        // Failed/missing cache recovery after this entry uses the existing explicit Retry action.
        if (!liveCacheReady) liveSynchronize()
    }
}

/** An Apply may replace the grid scope while later edits keep this captured modal visit open. */
@Composable
internal fun <T> BrowseQueryModalVisit(sessionKey: String, focusOwner: T, content: @Composable (T) -> Unit) {
    key(sessionKey) {
        val capturedFocusOwner = remember { focusOwner }
        content(capturedFocusOwner)
    }
}
