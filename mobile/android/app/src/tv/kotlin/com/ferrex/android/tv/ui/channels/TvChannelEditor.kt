package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.appearance.pageGround
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.image.*
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.channels.*
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.components.FerrexAsyncImage

/** The editor and Following picker request only the visible series artwork. */
@Composable
internal fun tvChannelArtwork(
    binding: ChannelBinding, images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?,
    demand: (Set<ImageRequestKey>) -> Unit,
): PhoneChannelArtwork {
    val visible = remember(binding) { mutableStateMapOf<ImageRequestKey, Int>() }
    val needed = visible.keys.toSet()
    val report by rememberUpdatedState(demand)
    LaunchedEffect(binding, needed) { report(needed) }
    DisposableEffect(binding) { onDispose { report(emptySet()) } }
    return { key, title, frame ->
        DisposableEffect(binding, key) {
            if (key != null) visible[key] = (visible[key] ?: 0) + 1
            onDispose {
                if (key != null) {
                    val remaining = (visible[key] ?: 1) - 1
                    if (remaining > 0) visible[key] = remaining else visible.remove(key)
                }
            }
        }
        if (loader != null && key != null && images[key] is ImageResolution.Ready)
            FerrexAsyncImage(images[key], loader, title, frame, category = key.category)
        else ChannelCover(title.orEmpty(), frame)
    }
}

/** Remote entry starts on the side rail so opening a form never summons
 * the keyboard. Right moves into the shared picker or review. */
@Composable
internal fun TvChannelEditor(
    p: TvChannelPresentation, manager: TvChannelManagement, library: ChannelLibrary, list: LazyListState,
    images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, demand: (Set<ImageRequestKey>) -> Unit,
    syncLibrary: (String) -> Unit, focus: TvFocusRestorer,
) {
    val model = p.model.authoring ?: return
    val form = model.form
    val step = form.navigation
    val location = when {
        step.episodeEditor != null -> "Included episodes"
        step.reviewing -> "Review lineup"
        step.sourceEditor != null || step.pickedSource != null -> "Source settings"
        step.picker != null -> "Choose sources"
        form.editingChannelId != null -> "Edit channel"
        else -> "New channel"
    }
    val artwork = tvChannelArtwork(form.key.binding, images, loader, demand)
    val feature = manager.feature
    fun back() {
        if (!manager.active()) return
        if (step.sourceEditor == null && step.pickedSource == null && step.picker == null && !step.reviewing) {
            feature.hideEditor(form.key)
        } else feature.editNavigation(form.key) {
            when {
                it.episodeEditor != null -> it.copy(episodeEditor = null)
                it.reviewing -> it.copy(reviewing = false)
                it.pickedSource != null -> it.copy(pickedSource = null, newSettings = null, picker = "personal")
                it.sourceEditor != null -> it.copy(sourceEditor = null, originalSettings = null)
                else -> it.copy(picker = null)
            }
        }
    }
    Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
        Column(Modifier.weight(.34f).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            TvCompactText(location, TvCompactTextRole.Heading, maxLines = 2)
            key(location) {
                TvButtonRow(listOf(
                    TvButtonAction("back", if (step.reviewing || step.picker != null || step.sourceEditor != null ||
                        step.pickedSource != null) "Back" else "Keep draft", TvActionRole.Back, onSelect = ::back)
                ), focusRestorer = focus, surfaceKey = "channel-editor", autoFocus = true, compact = true)
            }
            TvCompactText(when {
                step.episodeEditor != null -> "Use a season number alone for a whole season."
                step.reviewing -> "Check the order. Save when it looks right."
                step.picker != null -> "Choose a library or collection, then select a title."
                step.sourceEditor != null || step.pickedSource != null -> "Choose whether these titles update each viewer’s library history."
                model is ChannelAuthoringReadModel.Personal -> "Name the channel, add sources and choose how long each turn lasts."
                (form.draft as? ChannelAuthoringDraft.Finite)?.replacing != null ->
                    "Choose new titles or filters. Restore the original selection any time before saving."
                model is ChannelAuthoringReadModel.Finite && form.lineup == null &&
                    (model.source is FiniteSource.Proposal || model.source is FiniteSource.Filter) ->
                    "Review the saved selection or replace it with new titles or filters."
                else -> "Choose titles, filters or a collection, then review the order."
            }, maxLines = 6)
            TvCompactText(if (step.reviewing && step.episodeEditor == null)
                "Move right to the preview. Use Up and Down to read the titles."
                else "Move right to edit. Select a text field to type.", TvCompactTextRole.Metadata, maxLines = 4)
        }
        Box(Modifier.weight(1f).fillMaxHeight(), contentAlignment = Alignment.TopCenter) {
            PhoneChannelTheme {
                Surface(Modifier.fillMaxSize(), color = pageGround(), contentColor = ChannelPhoneColors.Text) {
                    ChannelStateNotice(p.model, p.state.sending, { p.actions.reload() }, { p.actions.retryPending() }, null)
                    AndroidChannelEditor(feature, p.model, library, list, artwork, syncLibrary, status = {}, active = manager::active)
                }
            }
        }
    }
}
