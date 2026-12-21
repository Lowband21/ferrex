package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.verticalScroll
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.channels.ChannelLibrary
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.channels.ChannelStarter
import com.ferrex.android.ui.channels.StarterArtwork
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Use the same order as the phone's choices. Only offered actions are focusable. */
@Composable
internal fun TvChannelChoices(
    p: TvChannelPresentation, manager: TvChannelManagement, panels: TvChannelPanels,
    library: ChannelLibrary, options: StandardDesktopChannelsCapabilityV1?, enabled: Boolean,
    guideBack: (() -> Unit)? = null, autoFocus: Boolean = true,
) {
    val caps = p.state.capabilities
    val policy = FiniteChannelPolicy(caps?.max_entries ?: 50)
    val actions = buildList {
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
    }
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        TvCompactText(if (guideBack == null) "New channel" else "Make your first channel", TvCompactTextRole.Heading)
        TvCompactText(if (guideBack == null) "How would you like to watch?" else "Choose what plays together. Your place is saved when you leave.",
            TvCompactTextRole.WideTitle)
        TvChannelCards(actions, caps?.collectionSupported == true, autoFocus, guideBack ?: panels::back,
            refresh = if (guideBack != null) ({ p.actions.reload() }) else null)
    }
}

@Composable
private fun TvChannelCards(choices: List<TvButtonAction>, collections: Boolean, autoFocus: Boolean,
    close: () -> Unit, refresh: (() -> Unit)?) {
    val first = choices.firstOrNull { it.enabled }?.key
    val entry = remember { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    var measured by remember { mutableIntStateOf(0) }
    val width = with(LocalDensity.current) { measured.toDp() }
    val gap = 14.dp
    val visible = choices.size.coerceAtLeast(1)
    val overflow = width + gap < (216.dp + gap) * visible
    // Leave the edge of the next choice on screen to signal horizontal navigation.
    val hint = if (overflow) 68.dp else 0.dp
    val count = ((width - hint + gap) / (216.dp + gap)).toInt().coerceIn(1, visible)
    val cardWidth = ((width - gap * (count - 1) - hint) / count).coerceIn(216.dp, 296.dp)
    LaunchedEffect(allowed, first, autoFocus) { if (allowed && autoFocus) entry.requestFocus() }
    Row(Modifier.fillMaxWidth().onSizeChanged { measured = it.width }
        .tvCompactFocusViewport().horizontalScroll(rememberScrollState())
        .padding(TvCompactGeometry.focusViewportInset), horizontalArrangement = Arrangement.spacedBy(gap)) {
        choices.forEach { action ->
            val choice = ChannelStarter.entries.firstOrNull { it.key == action.key }
            val detail = choice?.description(collections).orEmpty()
            key(action.key) {
                TvCompactButton(action.label, action.onSelect, Modifier.width(cardWidth), enabled = action.enabled,
                    role = action.role, focusRequester = if (action.key == first) entry else null,
                    contentDescription = "${action.label}. $detail", containerColor = ModernBrowseTheme.DetailsAction) {
                    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (choice != null) StarterArtwork(choice, Modifier.fillMaxWidth().height(108.dp))
                        TvCompactText(action.label, TvCompactTextRole.Section)
                        TvCompactText(detail, TvCompactTextRole.ContinueTitle, minLines = 4, color = ModernBrowseTheme.Muted)
                    }
                }
            }
        }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        TvCompactButton(if (refresh == null) "Cancel" else "Back", close, role = TvActionRole.Back,
            focusRequester = if (first == null) entry else null)
        if (refresh != null) TvCompactButton("Refresh", refresh, role = TvActionRole.Retry)
    }
}
