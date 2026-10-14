package com.ferrex.android.ui.home

import com.ferrex.android.core.channels.*
import com.ferrex.android.core.companion.CompanionActionFence
import com.ferrex.android.core.companion.CompanionStartTarget

/** Original board and destination frame survive the entire forwarding chain. */
internal fun phoneChannelRemotePlay(
    shownFence: ChannelFeatureFence,
    shownBoard: ChannelBoardReadModel,
    displayed: CompanionActionFence,
    latest: () -> ChannelFeatureReadModel,
    callerCurrent: () -> Boolean,
    eligible: (CompanionStartTarget, CompanionActionFence) -> Boolean,
    stage: (CompanionStartTarget, CompanionActionFence, String) -> Boolean,
): ChannelDisplayedRemotePlay? {
    fun definition(board: ChannelBoardReadModel): Pair<String, Long> = when (board) {
        is ChannelBoardReadModel.Finite -> board.definition.id to board.definition.revision
        is ChannelBoardReadModel.Personal -> board.definition.id to board.definition.revision
    }
    val original = definition(shownBoard)
    fun current(): Boolean {
        val now = latest()
        val board = now.board ?: return false
        return callerCurrent() && now.fence == shownFence && board::class == shownBoard::class &&
            definition(board) == original && board.localPlay.reason == "channel_selected_destination_requires_companion"
    }
    val target = when (shownBoard) {
        is ChannelBoardReadModel.Finite -> CompanionStartTarget.FiniteChannel(original.first)
        is ChannelBoardReadModel.Personal -> CompanionStartTarget.PersonalChannel(original.first)
    }
    return ChannelDisplayedRemotePlay.capture(shownFence, shownBoard, displayed, current() && eligible(target, displayed)) {
        capturedTarget, capturedFrame, title -> current() && eligible(capturedTarget, capturedFrame) && stage(capturedTarget, capturedFrame, title)
    }
}
