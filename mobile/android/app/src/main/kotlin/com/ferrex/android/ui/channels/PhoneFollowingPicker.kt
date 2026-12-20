package com.ferrex.android.ui.channels

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.remoteFocusRing

/** Following uses the existing series membership command. It cannot be
 * created by saving a new personal channel with the same name. */
@Composable
internal fun FollowSeriesPicker(
    feature: ChannelFeatureAdapter, fence: ChannelFeatureFence, library: ChannelLibrary, artwork: PhoneChannelArtwork,
    active: () -> Boolean, onBack: () -> Unit, modifier: Modifier = Modifier,
) {
    var search by remember(fence) { mutableStateOf(ChannelAuthoringPickerState(catalog = "series")) }
    var picked by remember(fence) { mutableStateOf<ChannelAuthoringSourceSelection?>(null) }
    var membership by remember(fence) { mutableStateOf<ChannelFollowingReadState?>(null) }
    var changed by remember(fence) { mutableStateOf(false) }
    val visible by rememberUpdatedState(active)
    var mounted by remember(fence) { mutableStateOf(true) }
    fun current() = mounted && visible() && feature.currentFence() == fence
    DisposableEffect(fence) { onDispose { mounted = false } }
    LaunchedEffect(feature, fence) {
        if (current()) feature.loadFollowing(fence.binding, refresh = true)
        feature.controller.followingChanges.collect {
            if (current()) membership = feature.controller.admittedFollowing()
        }
    }
    BackHandler(onBack = onBack)
    PhoneChannelPicker(feature, null, fence, library.libraries, "following", search, { change -> search = change(search) },
        rememberLazyListState(), onBack, { selected ->
            if (current()) {
                changed = false
                picked = selected
            }
        }, {}, artwork, library.scopedLibrary, modifier)
    val selection = picked ?: return
    val target = selection.option.followTarget
    val read = membership?.takeIf { it.key?.binding == fence.binding }
    val key = read?.key
    val ready = read != null && key != null && read.fresh && !read.loading && read.failure == null
    val existing = read?.members?.firstOrNull { it.canonical_series_key == target?.canonicalSeriesKey }?.channel_id
    val remote = LocalChannelBackInShell.current
    val cancel = remember(selection) { FocusRequester() }
    AlertDialog(
        onDismissRequest = { picked = null },
        title = { Text(selection.option.title) },
        text = { Text(when {
            changed -> "The guide changed. Return to Channels and try again."
            target == null -> "This series is missing an identifier. You can still add it to a personal channel."
            read == null || read.loading -> "Checking Following…"
            !ready -> "Couldn't check whether you already follow this series."
            existing != null -> "You follow this series. Open the channel to see what’s next or edit its sources to stop following."
            else -> "Add this series to Following? New episodes will join automatically."
        }) },
        confirmButton = {
            when {
                changed -> TextButton(onBack, Modifier.remoteFocusRing(remote)) { Text("Back to Channels") }
                target != null && ready && key != null -> TextButton({
                    if (!current()) return@TextButton
                    if (feature.chooseFollowing(fence, selection, key, existing)) onBack() else changed = true
                }, Modifier.remoteFocusRing(remote)) { Text(if (existing != null) "Open channel" else "Follow series") }
                target != null && read != null && !read.loading -> TextButton({
                    if (current()) feature.loadFollowing(fence.binding, refresh = true)
                }, Modifier.remoteFocusRing(remote)) { Text("Try again") }
                else -> Unit
            }
        },
        dismissButton = {
            RemoteDialogFocus(remote, cancel)
            TextButton({ picked = null }, Modifier.focusRequester(cancel).remoteFocusRing(remote)) { Text("Cancel") }
        },
    )
}
