package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.lazy.LazyListState
import com.ferrex.android.core.channels.ChannelHomePresentation

/** Separate owner admission; summary/current/forecast facts never mint a Play capability. */
internal data class TvHomeChannelPlayAction(val label: String, val enabled: Boolean, val onPlay: () -> Unit)
internal data class TvHomeChannelActions(val onOpen: (() -> Unit)?, val play: TvHomeChannelPlayAction? = null)

/** Root supplies complete authorized Home source IDs in saved order, never the directory's first N.
 * The same root retains this rail and the current Home visit, admits bounded visible reads, resolves
 * authorized poster keys, and fences Open/Play to current scope. This leaf owns no feature/store/API.
 */
internal data class TvHomeChannelsRowBinding(
    val ownerKey: Any,
    val channelIds: List<String>,
    val presentation: ChannelHomePresentation?,
    val listState: LazyListState,
    val actions: Map<String, TvHomeChannelActions>,
    val isCurrent: () -> Boolean,
    val onVisibleChannels: (List<String>) -> Unit,
    val onRetry: (() -> Unit)? = null,
    val viewportReceiver: Any? = null,
    val placements: Map<String, com.ferrex.android.core.home.HomeChannelPlacement> = emptyMap(),
)
