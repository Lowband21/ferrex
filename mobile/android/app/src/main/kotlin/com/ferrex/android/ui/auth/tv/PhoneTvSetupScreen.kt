package com.ferrex.android.ui.auth.tv

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.connection.PhoneTvSetupCoordinator.Stage
import com.ferrex.android.core.connection.PhoneTvSetupCoordinator.State
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Opened by scanning the QR code on a TV's server chooser. Sends nothing until Set up TV. */
@Composable
internal fun PhoneTvSetupScreen(state: State, onConfirm: () -> Unit, onClose: () -> Unit, modifier: Modifier = Modifier) {
    BackHandler(onBack = onClose)
    TvAuthorizationSurface(modifier) {
        Column(Modifier.widthIn(max = 720.dp).fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)
            .padding(horizontal = 24.dp, vertical = 16.dp)) {
            TextButton(onClick = onClose, modifier = Modifier.testTag("phone-tv-setup-close")) { Text("‹  Back", color = ModernBrowseTheme.Text) }
            Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(18.dp)) {
                Spacer(Modifier.height(20.dp))
                Text(title(state.stage), style = MaterialTheme.typography.headlineLarge, modifier = Modifier.semantics { heading() })
                Text(body(state), style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted,
                    modifier = Modifier.testTag("phone-tv-setup-body").semantics { liveRegion = LiveRegionMode.Polite })
                if (state.serverName.isNotEmpty()) {
                    HorizontalDivider(color = ModernBrowseTheme.Muted.copy(alpha = .3f))
                    IdentityRow("Server", state.serverName)
                    HorizontalDivider(color = ModernBrowseTheme.Muted.copy(alpha = .3f))
                }
                if (state.stage == Stage.Sending || state.stage == Stage.Connecting) CircularProgressIndicator(Modifier.size(28.dp))
            }
            Column(Modifier.fillMaxWidth().padding(top = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when (state.stage) {
                    Stage.Confirm -> {
                        PhoneAction("Set up TV", onConfirm)
                        PhoneAction("Cancel", onClose, secondary = true)
                    }
                    Stage.Sending, Stage.Connecting -> PhoneAction("Cancel", onClose, secondary = true)
                    Stage.SignedIn, Stage.Failed -> PhoneAction("Done", onClose)
                }
            }
        }
    }
}

private fun title(stage: Stage) = when (stage) {
    Stage.Confirm -> "Set up this TV?"
    Stage.Sending -> "Sending to the TV"
    Stage.Connecting -> "The TV is connecting"
    Stage.SignedIn -> "The TV is ready"
    Stage.Failed -> "TV setup didn’t finish"
}

private fun body(state: State) = when (state.stage) {
    Stage.Confirm -> "The TV will connect to your server. Then you can approve its sign-in here. Keep this phone on the same Wi-Fi as the TV."
    Stage.Sending -> "Reaching the TV on your network."
    Stage.Connecting -> "The TV is connecting to your server. Its sign-in request opens here next."
    Stage.SignedIn -> "The TV was already signed in to this server."
    Stage.Failed -> state.message.orEmpty()
}
