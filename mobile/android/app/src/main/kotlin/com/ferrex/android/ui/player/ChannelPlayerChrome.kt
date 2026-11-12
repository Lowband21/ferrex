package com.ferrex.android.ui.player

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** Shared phone/TV channel identity and recoverable actions, above the native picture. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ChannelPlayerChrome(session: PlaybackSessionViewModel, onExit: () -> Unit, modifier: Modifier = Modifier) {
    val status by session.host.channelStatus.collectAsState()
    val channel = status ?: return
    Surface(modifier.padding(16.dp).widthIn(max = 640.dp), color = MaterialTheme.colorScheme.surface.copy(alpha = .96f)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(channel.title, style = MaterialTheme.typography.titleMedium)
            channel.position?.let { position ->
                Text("Channel · Item $position" + (channel.total?.let { " of $it" } ?: ""), style = MaterialTheme.typography.bodyMedium)
            }
            channel.upNext?.takeIf { it.isNotBlank() }?.let { next ->
                Text((if (channel.nextIsPreview) "Next turn preview · " else "Up next · ") + next,
                    style = MaterialTheme.typography.bodyMedium, maxLines = 2,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            }
            channel.problem?.let { problem ->
                Text(problem, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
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
