package com.ferrex.android.ui.auth.tv

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.tv.*
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.devicePlatformName
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Root-owned labels accompany the exact authenticated binding, never a QR-supplied account/server. */
data class PhoneTvAuthorizationIdentity(val binding: TvPhoneBinding, val serverName: String, val accountName: String)

/** Approved111228d8 identity-review composition. Commands belong to the retained root owner. */
@Composable
fun PhoneTvAuthorizationScreen(
    identity: PhoneTvAuthorizationIdentity,
    state: TvPhoneApprovalState,
    nowElapsedMillis: Long,
    onReviewCode: (String) -> Unit,
    onDecision: (Boolean) -> Unit,
    onCheckDecision: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    initialCode: String? = null,
    differentServer: Boolean = false,
    onEnrollPhone: (() -> Unit)? = null,
) {
    var code by rememberSaveable(identity.binding, initialCode) { mutableStateOf(initialCode.orEmpty()) }
    // A fresh Account entry after a settled request, or a newly matched QR, starts
    // the existing code-entry view. Stage updates keep the result of the current request visible.
    var enterNewCode by rememberSaveable(identity.binding, initialCode) {
        mutableStateOf(initialCode != null || state.stage in setOf(TvPhoneStage.Approved, TvPhoneStage.Rejected, TvPhoneStage.Expired, TvPhoneStage.Unavailable))
    }
    val acceptedWorkPending = state.stage in setOf(TvPhoneStage.Loading, TvPhoneStage.Submitting, TvPhoneStage.DecisionUnknown)
    val entry = !differentServer && !acceptedWorkPending && (state.stage == TvPhoneStage.EnterCode || enterNewCode)
    val canAct = nowElapsedMillis >= state.nextActionAtMillis
    fun reviewEnteredCode() {
        if (!canAct || acceptedWorkPending || differentServer) return
        val normalized = normalizeTvCode(code) ?: return
        enterNewCode = false
        onReviewCode(normalized)
    }
    BackHandler(onBack = onBack)
    TvAuthorizationSurface(modifier) {
        Column(Modifier.widthIn(max = 720.dp).fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing).imePadding().padding(horizontal = 24.dp, vertical = 16.dp)) {
            TextButton(onClick = onBack, modifier = Modifier.testTag("phone-tv-auth-back")) { Text("‹  Account", color = ModernBrowseTheme.Text) }
            Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(18.dp)) {
                Spacer(Modifier.height(20.dp))
                Text(if (!entry && !differentServer && state.failure == TvFailure.Denied)
                    (if (state.decisionRefused) "TV sign-in refused" else "Phone enrollment required") else phoneTitle(state.stage, entry, differentServer), style = MaterialTheme.typography.headlineLarge,
                    modifier = Modifier.semantics { heading() })
                Text(phoneBody(state.stage, entry, differentServer), style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                HorizontalDivider(color = ModernBrowseTheme.Muted.copy(alpha = .3f))
                if (!entry && !differentServer) {
                    state.deviceName?.let { IdentityRow("TV", it) }
                    state.platform?.let { IdentityRow("Platform", devicePlatformName(it)) }
                }
                IdentityRow("Server", identity.serverName)
                if (!differentServer) IdentityRow("Account", identity.accountName)
                HorizontalDivider(color = ModernBrowseTheme.Muted.copy(alpha = .3f))
                when {
                    entry -> OutlinedTextField(
                        value = code,
                        onValueChange = { code = it.take(16) },
                        label = { Text("TV code") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth().testTag("phone-tv-auth-code"),
                        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false, imeAction = ImeAction.Go),
                        keyboardActions = KeyboardActions(onGo = { reviewEnteredCode() }),
                    )
                    state.stage == TvPhoneStage.Review -> {
                        Text("This signs the TV in as ${identity.accountName}. " + if (state.rememberDevice == true)
                            "This TV will be remembered for automatic sign-in." else "This TV won’t be remembered for automatic sign-in.",
                            style = MaterialTheme.typography.bodyLarge)
                        Text("Only approve a request you started.", style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted)
                    }
                    state.stage in setOf(TvPhoneStage.Loading, TvPhoneStage.Submitting) -> CircularProgressIndicator(Modifier.size(28.dp))
                    state.stage == TvPhoneStage.Unavailable -> Text(if (state.decisionRefused) decisionFailure(state.failure) else phoneFailure(state.failure),
                        style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted)
                }
                Spacer(Modifier.height(8.dp))
            }
            Column(Modifier.fillMaxWidth().padding(top = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when {
                    differentServer -> PhoneAction("Back to account", onBack)
                    entry -> PhoneAction("Review TV", ::reviewEnteredCode, canAct && normalizeTvCode(code) != null)
                    state.stage == TvPhoneStage.Unavailable && state.failure == TvFailure.Denied && !state.decisionRefused -> {
                        onEnrollPhone?.let { PhoneAction("Set up this phone", it, canAct) }
                        PhoneAction("Enter a new code", { enterNewCode = true }, canAct, secondary = true)
                        PhoneAction("Back to account", onBack, secondary = true)
                    }
                    state.stage == TvPhoneStage.Review -> {
                        PhoneAction("Approve sign-in", { onDecision(true) }, canAct)
                        PhoneAction("Reject request", { onDecision(false) }, canAct, secondary = true)
                    }
                    state.stage == TvPhoneStage.DecisionUnknown -> PhoneAction("Check decision", onCheckDecision, canAct)
                    state.stage in setOf(TvPhoneStage.Expired, TvPhoneStage.Unavailable) -> PhoneAction("Enter a new code", { code = ""; enterNewCode = true }, canAct)
                    state.stage in setOf(TvPhoneStage.Approved, TvPhoneStage.Rejected) -> PhoneAction("Done", onBack)
                }
            }
        }
    }
}

@Composable
internal fun IdentityRow(label: String, value: String) {
    Column(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Text(label, style = MaterialTheme.typography.bodySmall, color = ModernBrowseTheme.Muted)
        Text(value, style = MaterialTheme.typography.titleLarge)
    }
}
@Composable
internal fun PhoneAction(label: String, action: () -> Unit, enabled: Boolean = true, secondary: Boolean = false) {
    FerrexActionButton(label = label, onClick = action, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        role = if (secondary) FerrexActionRole.Secondary else FerrexActionRole.Primary) {
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}
private fun phoneTitle(stage: TvPhoneStage, entry: Boolean, differentServer: Boolean): String = when {
    differentServer -> "Choose the matching server"
    entry -> "Sign in to a TV"
    else -> when (stage) {
        TvPhoneStage.EnterCode -> "Sign in to a TV"
        TvPhoneStage.Loading -> "Checking this TV"
        TvPhoneStage.Review -> "Sign in to this TV?"
        TvPhoneStage.Submitting -> "Sending your decision"
        TvPhoneStage.DecisionUnknown -> "Checking your decision"
        TvPhoneStage.Approved -> "TV sign-in approved"
        TvPhoneStage.Rejected -> "Request rejected"
        TvPhoneStage.Expired -> "This code has expired"
        TvPhoneStage.Unavailable -> "TV sign-in unavailable"
    }
}
private fun phoneBody(stage: TvPhoneStage, entry: Boolean, differentServer: Boolean): String = when {
    differentServer -> "This code is for a different server. Open that server in Ferrex before reviewing the TV."
    entry -> "Enter the eight-character code on your TV."
    else -> when (stage) {
        TvPhoneStage.EnterCode -> "Enter the eight-character code on your TV."
        TvPhoneStage.Loading -> "Checking the request on your selected server."
        TvPhoneStage.Review -> "Check that this is the TV you’re using."
        TvPhoneStage.Submitting -> "Keep Ferrex open while your decision is sent."
        TvPhoneStage.DecisionUnknown -> "Your response may have reached the server. Check before trying again."
        TvPhoneStage.Approved -> "Your TV can now finish signing in."
        TvPhoneStage.Rejected -> "The TV has not been signed in."
        TvPhoneStage.Expired -> "Get a new code on the TV, then enter it here."
        TvPhoneStage.Unavailable -> "This request could not be reviewed."
    }
}
/** The server refused the approval itself; no decision was recorded. */
private fun decisionFailure(failure: TvFailure?): String = when (failure) {
    TvFailure.Denied -> "The server would not sign in this TV from a phone. On the TV, choose Use username and password."
    TvFailure.Conflict, TvFailure.NotFound -> "This request is no longer waiting for approval. Get a new code on the TV, then try again."
    TvFailure.RateLimited -> "Too many attempts. Wait a moment, get a new code on the TV, then try again."
    TvFailure.AuthenticationRequired -> "Sign in on this phone again, then get a new code on the TV."
    else -> "The server refused this approval. Get a new code on the TV, then try again."
}
private fun phoneFailure(failure: TvFailure?): String = when (failure) {
    TvFailure.NotFound -> "The code was not found or is no longer available. Check the code and selected server."
    TvFailure.AuthenticationRequired -> "Sign in on this phone before reviewing the TV."
    TvFailure.Denied -> "Enroll this phone with your account PIN before approving a TV. You may first need to verify your password. You can also choose Use username and password on the TV."
    TvFailure.RateLimited -> "Wait a moment before trying again."
    TvFailure.StaleScope -> "The account or server changed. Open TV sign-in from the current account."
    else -> "Check your connection and try again."
}

/** The picture behind the pages with the existing Inter/button primitives. */
@Composable
internal fun TvAuthorizationSurface(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val colors = MaterialTheme.colorScheme.copy(primary = ModernBrowseTheme.Teal, onPrimary = ModernBrowseTheme.Canvas,
        background = ModernBrowseTheme.Canvas, surface = ModernBrowseTheme.Canvas,
        primaryContainer = ModernBrowseTheme.DetailsAction, secondary = ModernBrowseTheme.Teal,
        onSurface = ModernBrowseTheme.Text, onBackground = ModernBrowseTheme.Text, onSurfaceVariant = ModernBrowseTheme.Muted,
        outline = ModernBrowseTheme.Teal)
    MaterialTheme(colorScheme = colors) {
        ModernBrowseTypography {
            CompositionLocalProvider(LocalContentColor provides ModernBrowseTheme.Text) {
                Box(modifier.fillMaxSize().background(ModernBrowseTheme.Canvas), contentAlignment = androidx.compose.ui.Alignment.TopCenter) {
                    SelectedBackgroundHost(enabled = true) {
                        Box(Modifier.fillMaxSize(), contentAlignment = androidx.compose.ui.Alignment.TopCenter) { content() }
                    }
                }
            }
        }
    }
}
