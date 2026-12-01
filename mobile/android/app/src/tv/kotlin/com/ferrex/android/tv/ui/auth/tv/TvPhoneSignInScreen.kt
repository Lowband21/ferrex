package com.ferrex.android.tv.ui.auth.tv

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.auth.tv.*
import com.ferrex.android.tv.ui.foundation.TvFocusableButton
import com.ferrex.android.tv.ui.foundation.TvFocusableStyle
import com.ferrex.android.ui.auth.tv.*
import com.ferrex.android.tv.ui.TvCompactGeometry
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** All labels and the binding come from the selected connection, not a QR input. */
data class TvPhoneSignInIdentity(val binding: TvServerBinding, val serverName: String, val deviceName: String)

/**
 * Approved111228d8 QR/code/waiting/recovery composition. QR pixels are a foundation-owned platform slot:
 * render the exact supplied URI with a four-module quiet zone, no external request or secret payload.
 * Root resolves Cancel/Abandon before navigating to credential fallback; this leaf never navigates itself.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TvPhoneSignInScreen(
    identity: TvPhoneSignInIdentity,
    state: TvSignInState,
    onAction: (TvSignInAction) -> Unit,
    qrContent: @Composable (payload: String, modifier: Modifier) -> Unit,
    modifier: Modifier = Modifier,
    remainingSeconds: Int? = null,
    actionsEnabled: Boolean = true,
) {
    val presentation = tvSignInPresentation(state)
    val firstAction = presentation.actions.firstOrNull()?.action
    val firstFocus = remember(identity.binding, firstAction) { FocusRequester() }
    LaunchedEffect(identity.binding, firstAction, actionsEnabled) {
        if (actionsEnabled && firstAction != null) runCatching { firstFocus.requestFocus() }
    }
    BackHandler { onAction(TvSignInAction.Back) }
    TvAuthorizationSurface(modifier) {
        Column(
            Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)
                .padding(horizontal = TvCompactGeometry.pageSideInset, vertical = TvCompactGeometry.pageVerticalInset),
        ) {
            Text("FERREX", style = MaterialTheme.typography.bodySmall)
            Text(presentation.title, style = MaterialTheme.typography.displaySmall,
                modifier = Modifier.padding(top = 24.dp, bottom = 12.dp).semantics { heading() })
            Text("${identity.deviceName} · ${identity.serverName}", style = MaterialTheme.typography.titleMedium, color = ModernBrowseTheme.Muted)
            BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                val large = LocalDensity.current.fontScale > 1.3f
                val stacked = maxWidth < 680.dp || (large && maxWidth < 900.dp)
                val qrSize = (maxWidth * .21f).coerceIn(176.dp, 300.dp)
                Column(Modifier.fillMaxWidth().align(Alignment.CenterStart).verticalScroll(rememberScrollState()).padding(vertical = 24.dp)) {
                    if (presentation.showCode) {
                        val code = state.code!!
                        val payload = remember(identity.binding, code) { TvAuthorizationLink.encode(identity.binding.serverId, code) }
                        if (stacked) {
                            qrContent(payload, Modifier.size(qrSize).background(androidx.compose.ui.graphics.Color.White)
                                .testTag("tv-auth-qr").semantics { contentDescription = "Scan with your phone to review this TV sign-in" })
                            Spacer(Modifier.height(24.dp))
                            TvCodeInstructions(code, presentation.body, remainingSeconds)
                        } else Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(48.dp)) {
                            qrContent(payload, Modifier.size(qrSize).background(androidx.compose.ui.graphics.Color.White)
                                .testTag("tv-auth-qr").semantics { contentDescription = "Scan with your phone to review this TV sign-in" })
                            Column(Modifier.weight(1f)) { TvCodeInstructions(code, presentation.body, remainingSeconds) }
                        }
                    } else Text(presentation.body, style = MaterialTheme.typography.titleLarge, color = ModernBrowseTheme.Muted,
                        modifier = Modifier.widthIn(max = 960.dp).semantics { liveRegion = LiveRegionMode.Polite })
                }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(20.dp), verticalArrangement = Arrangement.spacedBy(16.dp),
                modifier = Modifier.fillMaxWidth().padding(top = 12.dp)) {
                presentation.actions.forEachIndexed { index, action ->
                    TvFocusableButton(label = action.label, onClick = { onAction(action.action) }, enabled = actionsEnabled,
                        focusRequester = if (index == 0) firstFocus else null,
                        style = if (index == 0 && !presentation.showCode) TvFocusableStyle.Primary else TvFocusableStyle.Secondary,
                        containerColor = if (index == 0 && !presentation.showCode) androidx.compose.ui.graphics.Color(0xFF285E68) else ModernBrowseTheme.DetailsAction,
                        contentColor = ModernBrowseTheme.Text, modifier = Modifier.widthIn(max = 560.dp),
                        testTag = "tv-auth-${action.action.name}")
                }
            }
        }
    }
}

@Composable
private fun TvCodeInstructions(code: String, status: String, remainingSeconds: Int?) {
    Text("Scan this code with your phone.", style = MaterialTheme.typography.titleLarge)
    Text("Or open Ferrex → Account → Sign in to a TV.", style = MaterialTheme.typography.titleLarge,
        color = ModernBrowseTheme.Muted, modifier = Modifier.padding(top = 12.dp))
    Text(code.chunked(4).joinToString(" "), style = MaterialTheme.typography.displayLarge.copy(fontSize = 72.sp, letterSpacing = 6.sp),
        modifier = Modifier.padding(vertical = 12.dp).testTag("tv-auth-code").semantics { contentDescription = "TV code ${code.toCharArray().joinToString(" ")}" })
    Text(if (remainingSeconds != null) "Code expires in ${remainingSeconds.coerceAtLeast(0) / 60}:${(remainingSeconds.coerceAtLeast(0) % 60).toString().padStart(2, '0')}"
        else "This code expires shortly.", style = MaterialTheme.typography.titleMedium, color = ModernBrowseTheme.Muted)
    Text(status, style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 16.dp).semantics { liveRegion = LiveRegionMode.Polite })
}
