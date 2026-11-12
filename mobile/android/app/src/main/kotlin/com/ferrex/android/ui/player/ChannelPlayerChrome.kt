package com.ferrex.android.ui.player

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

/** Shared phone/TV channel identity and recoverable actions, above the native picture. */
@Composable
internal fun ChannelPlayerChrome(session: PlaybackSessionViewModel, onExit: () -> Unit, modifier: Modifier = Modifier) {
    val status by session.host.channelStatus.collectAsState()
    val channel = status ?: return
    Surface(modifier.padding(16.dp).widthIn(max = 640.dp), color = MaterialTheme.colorScheme.surface.copy(alpha = .96f)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(channel.title, style = MaterialTheme.typography.titleMedium)
            channel.position?.let { Text("Channel · Item $it", style = MaterialTheme.typography.bodyMedium) }
            channel.problem?.let { problem ->
                Text(problem, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = session.host.retryChannel, enabled = !channel.sending) { Text("Retry") }
                    TextButton(onClick = session.host.skipChannel, enabled = !channel.sending) { Text("Skip") }
                    TextButton(onClick = onExit) { Text("Exit channel") }
                }
                if (channel.pending && !channel.sending) TextButton(onClick = session.host.discardChannel) { Text("Discard and reload") }
            }
            if (channel.sending && channel.problem != null) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
}
