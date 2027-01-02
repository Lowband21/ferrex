package com.ferrex.android.ui.admin

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.admin.AdminIdentity
import com.ferrex.android.core.admin.AdminTransport
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.json.*

/** Account-backed on phone and TV. Playback tickets read the latest preference on every new item. */
@Composable
internal fun SubtitlePreferenceControls(transport: AdminTransport, identity: AdminIdentity,
    action: @Composable (String, Boolean, Boolean, () -> Unit) -> Unit = { label, enabled, selected, onClick ->
        TextButton(enabled = enabled, modifier = Modifier.fillMaxWidth(), onClick = onClick) {
            Text(if (selected) "$label · Selected" else label)
        }
    },
) {
    val scope = rememberCoroutineScope()
    var mode by remember(identity) { mutableStateOf<String?>(null) }
    var pending by remember(identity) { mutableStateOf(false) }
    var error by remember(identity) { mutableStateOf<String?>(null) }
    var writing by remember(identity) { mutableStateOf(false) }
    suspend fun load() {
        writing = false
        pending = true; error = null
        try {
            val response = transport.request(identity, "/users/me/preferences").jsonObject
            if (transport.isCurrent(identity)) mode = response["subtitle_mode"]?.jsonPrimitive?.content?.takeIf { it in listOf("auto", "on", "off") }
            if (mode == null) error = "Subtitle preferences require an updated server."
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (failure: Exception) { if (transport.isCurrent(identity)) error = failure.message ?: "Could not load subtitle preferences." }
        finally { pending = false }
    }
    LaunchedEffect(identity) { load() }
    Column(Modifier.fillMaxWidth().padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Subtitles", style = MaterialTheme.typography.titleMedium)
        Text("Auto keeps subtitles off when audio in the library language is available, and enables matching subtitles when it isn't.", style = MaterialTheme.typography.bodyMedium)
        for ((value, label) in listOf("auto" to "Auto", "on" to "On", "off" to "Off")) {
            action(label, !pending && mode != null, mode == value) {
                scope.launch {
                    writing = true
                    pending = true; error = null
                    try {
                        val reply = transport.request(identity, "/users/me/preferences", "PUT", buildJsonObject { put("subtitle_mode", value) }).jsonObject
                        val saved = reply["subtitle_mode"]?.jsonPrimitive?.content
                        if (transport.isCurrent(identity)) {
                            if (saved == value) mode = saved else error = "The preference was not confirmed. Refresh to check."
                        }
                    } catch (cancelled: CancellationException) { throw cancelled }
                    catch (failure: Exception) { if (transport.isCurrent(identity)) { mode = null; error = failure.message ?: "Could not save subtitle preferences. Refresh to check." } }
                    finally { pending = false }
                }
            }
        }
        if (pending) FerrexFeedback("Checking subtitle preference…", kind = FeedbackKind.Progress)
        error?.let {
            FerrexFeedback("Subtitle preference", it, if (writing) FeedbackKind.Alert else FeedbackKind.WarningToast, action = FerrexStatusAction("Refresh subtitle preference", enabled = !pending, rereads = !writing) {
                scope.launch { load() }
            })
        }
    }
}
