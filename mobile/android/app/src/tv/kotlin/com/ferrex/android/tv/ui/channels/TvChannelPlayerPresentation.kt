package com.ferrex.android.tv.ui.channels

import com.ferrex.android.core.channels.ChannelBoardReadModel
import com.ferrex.android.core.channels.ChannelPlaybackContext

/** Presentation of the same admitted Next action; root additionally fences the displayed native host. */
internal data class TvChannelPlayerPresentation(val nextLabel: String, val nextEnabled: Boolean, val next: () -> Unit)

internal fun tvChannelPlayerPresentation(presentation: TvChannelPresentation, nativeContext: ChannelPlaybackContext): TvChannelPlayerPresentation? {
    if (presentation.model.fence?.binding != nativeContext.binding) return null
    val matches = when (val board = presentation.board) {
        is ChannelBoardReadModel.Finite -> nativeContext is ChannelPlaybackContext.Finite && board.session?.ticket == nativeContext.ticket
        is ChannelBoardReadModel.Personal -> nativeContext is ChannelPlaybackContext.Personal && board.session?.ticket == nativeContext.ticket
        null -> false
    }
    if (!matches) return null
    val label = when (presentation.board) {
        is ChannelBoardReadModel.Finite -> "Next title"
        is ChannelBoardReadModel.Personal -> "Next turn"
        null -> return null
    }
    return TvChannelPlayerPresentation(label, presentation.nextTurnBound, { presentation.actions.nextTurn(); Unit })
}
