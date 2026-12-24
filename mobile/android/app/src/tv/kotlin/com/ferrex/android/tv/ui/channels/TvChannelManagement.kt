package com.ferrex.android.tv.ui.channels

import com.ferrex.android.core.channels.*

/** Only the visible TV visit can submit the action it displayed. The adapter
 * still checks the form, definition, session and pending command. */
internal class TvChannelManagement(
    val feature: ChannelFeatureAdapter,
    private val displayed: ChannelFeatureReadModel,
    private val viewCurrent: () -> Boolean,
) {
    fun active() = viewCurrent() && displayed.fence != null && displayed.fence == feature.currentFence()
    private fun ready(): ChannelFeatureFence? {
        if (!active()) return null
        val current = feature.controller.admittedState()
        return displayed.fence?.takeIf {
            !current.sending && current.pending == null && current.recoveryRestored &&
                current.status == ChannelFeatureStatus.Ready && feature.snapshot().authoring == null
        }
    }

    fun begin(draft: ChannelAuthoringDraft): Boolean {
        val fence = ready() ?: return false
        if (fence.scene.surface != ChannelSurface.Directory || feature.retainedForm() != null) return false
        return feature.beginNew(fence, draft)
    }

    fun reruns(options: StandardDesktopChannelsCapabilityV1?) =
        ready()?.let { feature.beginReruns(it, options) } == true

    fun resume(key: ChannelFormKey) = ready()?.let { feature.resumeAuthoring(it, key) } == true
    fun discard(key: ChannelFormKey): Boolean {
        if (ready() == null || feature.retainedForm()?.key != key) return false
        return feature.hideEditor(key, discard = true)
    }

    fun currentForArtwork(): ChannelBoardPresentation? {
        val fence = ready() ?: return null
        val board = displayed.board ?: return null
        val selected = feature.controller.admittedState().selected ?: return null
        return board.board.takeIf {
            fence.scene.surface == ChannelSurface.TurnBoard && it.canEdit && it.access?.is_owner != false &&
                selected.id == it.channelId && selected.revision == board.definitionRevision
        }
    }

    fun edit(): Boolean {
        val fence = ready() ?: return false
        val board = displayed.board ?: return false
        if (!board.board.canEdit || fence.scene.surface != ChannelSurface.TurnBoard ||
            feature.retainedForm()?.let { it.editingChannelId != board.board.channelId } == true) return false
        val state = feature.controller.admittedState()
        if (state.selected?.id != board.board.channelId || state.selected?.revision != board.definitionRevision) return false
        return feature.editSelected(fence)
    }

    fun archive(row: ChannelDirectoryItem): Boolean {
        val fence = ready() ?: return false
        val directory = displayed.directory ?: return false
        if (row !in (if (row.archived) directory.archived else directory.items)) return false
        return feature.setArchived(fence, row)
    }

    fun release(mode: ChannelMode) = ready()?.let { feature.release(it, mode) } == true

    fun apply(edit: UpcomingEdit): Boolean {
        val fence = ready() ?: return false
        if (!edit.changed || edit.base != (displayed.board as? ChannelBoardReadModel.Finite)?.session) return false
        return feature.applyUpcoming(fence, edit.base.lineup.id, edit.ids, edit.base)
    }
}

internal val ChannelBoardReadModel.definitionRevision get() = when (this) {
    is ChannelBoardReadModel.Personal -> definition.revision
    is ChannelBoardReadModel.Finite -> definition.revision
}
