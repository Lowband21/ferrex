package com.ferrex.android.tv.ui.channels

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.channels.*
import coil.ImageLoader
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution

internal sealed interface ChannelPanel {
    data object Create : ChannelPanel
    data object Following : ChannelPanel
    data class Archive(val row: ChannelDirectoryItem) : ChannelPanel
    data class Discard(val draft: ChannelFormKey) : ChannelPanel
    data class Upcoming(val session: FiniteChannelSession) : ChannelPanel
    data class Updated(val choice: UpdatedChannelLineup) : ChannelPanel
    data class Release(val mode: ChannelMode) : ChannelPanel
    data class Info(val section: ProgrammeSection) : ChannelPanel
}

/** Transient sheets belong to a specific server, account and visit. */
internal class TvChannelPanels {
    var showing by mutableStateOf<ChannelPanel?>(null)
    var message by mutableStateOf<String?>(null)

    fun act(accepted: Boolean) {
        showing = null
        message = if (accepted) null else "Channel changed. Check the latest guide and try again."
    }

    fun open(panel: ChannelPanel) { message = null; showing = panel }
    fun back() { showing = null }
}

@Composable
internal fun TvChannelPanel(
    p: TvChannelPresentation, manager: TvChannelManagement, panel: ChannelPanel, panels: TvChannelPanels,
    focus: TvFocusRestorer, library: ChannelLibrary, options: StandardDesktopChannelsCapabilityV1?,
    images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, demand: (Set<ImageRequestKey>) -> Unit,
) {
    BackHandler(enabled = manager.active(), onBack = panels::back)
    val enabled = p.state.pending == null && !p.state.sending && p.state.recoveryRestored && manager.active()
    when (panel) {
        ChannelPanel.Following -> {
            Column(Modifier.fillMaxSize()) {
                TvButtonRow(listOf(TvButtonAction("back", "Back to guide", TvActionRole.Back, onSelect = panels::back)),
                    focusRestorer = focus, surfaceKey = "channel-follow", autoFocus = true, compact = true)
                val fence = p.model.fence
                if (fence != null) PhoneChannelTheme {
                    FollowSeriesPicker(manager.feature, fence, library, tvChannelArtwork(fence.binding, images, loader, demand),
                        manager::active, panels::back, Modifier.weight(1f))
                }
            }
        }
        is ChannelPanel.Info -> {
            val board = p.board
            val fence = p.model.fence
            if (board == null || fence == null) {
                TvButtonRow(listOf(TvButtonAction("back", "Back", TvActionRole.Back, onSelect = panels::back)),
                    focusRestorer = focus, surfaceKey = "channel-info", autoFocus = true, compact = true)
            } else TvProgrammeInfo(board, panel.section, options, manager.feature.controller.programmeReads, fence, library, focus, panels::back)
        }
        is ChannelPanel.Updated -> TvUpdatedLineup(panel.choice, p, panels)
        is ChannelPanel.Upcoming -> TvUpcoming(panel.session, p, panels, manager, focus)
        else -> Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            val cancel = TvButtonAction("cancel", "Cancel", TvActionRole.Back, onSelect = panels::back)
            val actions = when (panel) {
                ChannelPanel.Create -> {
                    TvCompactText("New channel", TvCompactTextRole.Heading)
                    TvCompactText("How would you like to watch?", TvCompactTextRole.WideTitle)
                    val caps = p.state.capabilities
                    val policy = FiniteChannelPolicy(caps?.max_entries ?: 50)
                    buildList {
                        newPersonalDraft(caps)?.let { draft ->
                            add(TvButtonAction("personal", "Personal channel", TvActionRole.Primary, enabled) {
                                panels.act(manager.begin(draft))
                            })
                        }
                        if (options.reruns(caps) != null) {
                            add(TvButtonAction("reruns", "Favorite reruns", TvActionRole.Cache, enabled) {
                                panels.act(manager.reruns(options))
                            })
                        }
                        if (p.model.directory?.canCreateFinite == true) {
                            add(TvButtonAction("lineup", "Build a lineup", TvActionRole.Cache, enabled) {
                                panels.act(manager.begin(emptyFiniteManualDraft(library.libraries.singleOrNull()?.id.orEmpty(), policy)))
                            })
                            if (caps?.collectionSupported == true)
                                add(TvButtonAction("collection", "From collection", TvActionRole.Cache, enabled) {
                                    panels.act(manager.begin(emptyFiniteCollectionDraft("", policy)))
                                })
                        }
                        if (caps?.personalSupported == true && caps.personal_channels?.follow == true)
                            add(TvButtonAction("follow", "Follow a series", TvActionRole.Cache, enabled) {
                                panels.open(ChannelPanel.Following)
                            })
                        add(cancel)
                    }
                }
                is ChannelPanel.Archive -> {
                    val restore = panel.row.archived
                    TvCompactText(if (restore) "Restore this channel?" else "Archive this channel?", TvCompactTextRole.Heading)
                    TvCompactText(panel.row.title, TvCompactTextRole.Section)
                    TvCompactText(if (restore) "It will return to the guide." else "It will move to Archived. You can restore it there.")
                    listOf(cancel, TvButtonAction("confirm", if (restore) "Restore" else "Archive",
                        if (restore) TvActionRole.Primary else TvActionRole.Destructive, enabled) { panels.act(manager.archive(panel.row)) })
                }
                is ChannelPanel.Release -> {
                    TvCompactText("Exit this channel?", TvCompactTextRole.Heading)
                    TvCompactText("Keep your place and release playback on this TV.")
                    listOf(cancel, TvButtonAction("exit", "Exit channel", TvActionRole.Cache, enabled) { panels.act(manager.release(panel.mode)) })
                }
                is ChannelPanel.Discard -> {
                    TvCompactText("Discard this draft?", TvCompactTextRole.Heading)
                    TvCompactText("Only unsaved changes will be lost.")
                    listOf(cancel, TvButtonAction("discard", "Discard draft", TvActionRole.Destructive, enabled) { panels.act(manager.discard(panel.draft)) })
                }
                else -> emptyList()
            }
            if (panel == ChannelPanel.Create) TvChannelChoices(actions, cancel, p.state.capabilities?.collectionSupported == true)
            else TvButtonRow(actions, focusRestorer = null, surfaceKey = "channel-confirm", autoFocus = true, compact = true)
        }
    }
}
