package com.ferrex.android.ui.admin

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import com.ferrex.android.core.admin.AdminIdentity
import com.ferrex.android.core.admin.AdminTransport
import com.ferrex.android.core.admin.StoryPreference
import com.ferrex.android.core.admin.StoryPreference.State
import com.ferrex.android.ui.components.STORY_ERASE_WARNING
import com.ferrex.android.ui.components.STORY_OPT_IN
import com.ferrex.android.ui.components.StoryCardPreference
import com.ferrex.android.ui.components.storyVisibilityLabel
import kotlinx.coroutines.launch

/** Called outside the scrolling list. Recycling a row cannot repeat a
 * settings request or transfer an erase confirmation to another session. */
@Composable
internal fun rememberStoryPreference(
    transport: AdminTransport, identity: AdminIdentity, online: Boolean,
): StoryPreference? {
    if (!online || !transport.isCurrent(identity)) return null
    val preference = remember(transport, identity) { StoryPreference(transport, identity) }
    DisposableEffect(preference) { onDispose { preference.close() } }
    LaunchedEffect(preference) { preference.read() }
    return preference.takeIf { it.visible }
}

@Composable
internal fun StoryPreferenceControls(
    preference: StoryPreference,
    action: @Composable (String, FocusRequester?, () -> Unit) -> Unit = { label, first, click ->
        val modifier = if (first == null) Modifier else Modifier.focusRequester(first)
        OutlinedButton(onClick = click, modifier = modifier.fillMaxWidth()) { Text(label) }
    },
) {
    if (!preference.visible) return
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val display = remember(context) { StoryCardPreference(context) }
    var hidden by remember(display) { mutableStateOf(display.hidden) }
    Column(Modifier.fillMaxWidth().padding(vertical = 12.dp).testTag("account.story"),
        verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Story", style = MaterialTheme.typography.titleMedium)
        when (preference.state) {
            State.Hidden -> Unit
            State.Off -> {
                Text(STORY_OPT_IN, style = MaterialTheme.typography.bodyMedium)
                action("Turn on Story", null) { scope.launch { preference.enable() } }
            }
            State.On, State.Confirm -> {
                Text("Story is on for this account on all devices.", style = MaterialTheme.typography.bodyMedium)
                action("Turn off Story…", null, preference::askErase)
            }
            State.Saving -> LinearProgressIndicator(Modifier.fillMaxWidth())
            State.Uncertain -> {
                Text("Could not confirm the change. Check the current setting before trying again.")
                action("Check Story status", null) { scope.launch { preference.read() } }
            }
        }
        if (preference.state == State.On || preference.state == State.Off) {
            action(storyVisibilityLabel(hidden), null) {
                hidden = !hidden
                display.hidden = hidden
            }
            Text("Hiding the card keeps Story and your history unchanged.", style = MaterialTheme.typography.bodySmall)
        }
    }
    if (preference.state == State.Confirm) {
        val density = LocalDensity.current
        Dialog(onDismissRequest = preference::keep,
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn)) {
            CompositionLocalProvider(LocalDensity provides density) {
                val keep = remember { FocusRequester() }
                Surface(shape = MaterialTheme.shapes.large) {
                    Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text(STORY_ERASE_WARNING)
                        action("Keep Story on", keep, preference::keep)
                        action("Turn off and delete", null) { scope.launch { preference.erase() } }
                    }
                }
                LaunchedEffect(keep) { runCatching { keep.requestFocus() } }
            }
        }
    }
}
