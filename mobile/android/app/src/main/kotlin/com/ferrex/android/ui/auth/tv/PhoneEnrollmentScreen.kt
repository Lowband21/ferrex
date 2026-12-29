package com.ferrex.android.ui.auth.tv

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.auth.enrollment.*
import com.ferrex.android.ui.theme.ModernBrowseTheme

@Composable internal fun PhoneEnrollmentScreen(
    state: EnrollmentState, account: String, server: String, remembering: Boolean, rememberError: String?,
    playerUrl: String?, onPassword: (String, String, Boolean) -> Unit, onPin: (CharArray, CharArray) -> Unit,
    onRefresh: (Boolean) -> Unit, onFinished: () -> Unit, onNewCode: () -> Unit, onBack: () -> Unit,
) {
    // Intentionally not saveable: secrets never enter saved-state/recovery records.
    var password by remember(state.stage, account, server) { mutableStateOf("") }
    var code by remember(state.stage, account, server) { mutableStateOf("") }
    val form = remember(state.stage, account, server, playerUrl) { com.ferrex.android.ui.recovery.SignInForm(playerUrl) }
    val browser = androidx.compose.ui.platform.LocalUriHandler.current
    var pin by remember(state.stage) { mutableStateOf("") }
    var confirm by remember(state.stage) { mutableStateOf("") }
    var consent by remember { mutableStateOf(false) }
    val busy = state.busy || remembering
    val creating = state.status?.account_has_pin == false
    val locked = state.status?.let { it.remaining_attempts == 0 || it.locked_until?.let { until ->
        runCatching { java.time.Instant.parse(until).toEpochMilli() > System.currentTimeMillis() }.getOrDefault(true)
    } == true } == true
    BackHandler(onBack = onBack)
    TvAuthorizationSurface {
        Column(Modifier.widthIn(max = 720.dp).fillMaxSize().safeDrawingPadding().imePadding().padding(24.dp)
            .verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(18.dp)) {
            TextButton(onClick = onBack) { Text("Back to Account") }
            Text(when (state.stage) {
                EnrollmentStage.Password -> "Remember this phone"
                EnrollmentStage.Trusted -> "Phone ready"
                EnrollmentStage.Ready -> if (creating) "Create your account PIN" else "Verify your account PIN"
                EnrollmentStage.Unknown -> "Check phone enrollment"
                else -> "Set up this phone"
            }, style = MaterialTheme.typography.headlineLarge)
            Text(account, style = MaterialTheme.typography.titleLarge)
            Text(server, color = ModernBrowseTheme.Muted)
            state.code?.let { Text("TV code: $it", style = MaterialTheme.typography.titleMedium) }
            state.message?.let {
                val entering = state.stage == EnrollmentStage.Ready || state.stage == EnrollmentStage.Password
                FerrexFeedback("Phone enrollment", it, if (entering) FeedbackKind.WarningToast else FeedbackKind.Alert)
            }
            rememberError?.let { FerrexFeedback("Couldn’t remember this phone", it) }
            when (state.stage) {
                EnrollmentStage.Password -> {
                    Text("Sign in again as the same user to register this phone. Next, use your account PIN to enroll it for TV approval.")
                    if (form.provider) {
                        Text(form.instruction)
                        form.playerUrl?.let { url ->
                            TextButton(enabled = !busy, onClick = { runCatching { browser.openUri(url) } }) { Text("Open browser") }
                        }
                    } else OutlinedTextField(password, { password = it }, label = { Text("Password") }, enabled = !busy,
                        visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                        singleLine = true, modifier = Modifier.fillMaxWidth())
                    OutlinedTextField(code, { code = it }, label = { Text(if (form.provider) "Player code" else "Authenticator or recovery code, if enabled") },
                        enabled = !busy, visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                        singleLine = true, modifier = Modifier.fillMaxWidth())
                    if (form.playerUrl != null) TextButton(enabled = !busy, onClick = {
                        password = ""
                        code = ""
                        form.switchMethod()
                    }) { Text(form.switchLabel) }
                    Row {
                        Checkbox(consent, { consent = it }, enabled = !busy)
                        Text("Remember this phone for TV approval", modifier = Modifier.padding(top = 12.dp))
                    }
                    Button(onClick = {
                        onPassword(password, code, form.provider)
                        password = ""
                        code = ""
                    }, enabled = !busy && consent && (if (form.provider) code.isNotBlank() else password.isNotEmpty()), modifier = Modifier.fillMaxWidth()) {
                        Text(if (remembering) "Verifying…" else "Verify sign-in")
                    }
                }
                EnrollmentStage.Ready -> {
                    Text(if (creating) "This creates a PIN for your entire Ferrex account, including its other remembered devices. It will not replace an existing PIN."
                        else "Enter the existing PIN for your Ferrex account to enroll this phone. Your account PIN will stay the same.")
                    state.status?.let { status ->
                        Text(if (creating) "Use ${status.pin_policy.minLength}–${status.pin_policy.maxLength} ${if (status.pin_policy.requireNumeric) "digits" else "characters"}."
                            else "${status.remaining_attempts} PIN attempts remain.", color = ModernBrowseTheme.Muted)
                        status.locked_until?.let { Text("Locked until $it. Refresh status after the lockout ends.") }
                    }
                    OutlinedTextField(pin, { pin = it.take(128) }, label = { Text(if (creating) "New account PIN" else "Account PIN") },
                        enabled = !busy && !locked, visualTransformation = PasswordVisualTransformation(),
                        keyboardOptions = KeyboardOptions(keyboardType = if (state.status?.pin_policy?.requireNumeric != false) KeyboardType.NumberPassword else KeyboardType.Password),
                        singleLine = true, modifier = Modifier.fillMaxWidth())
                    if (creating) OutlinedTextField(confirm, { confirm = it.take(128) }, label = { Text("Confirm account PIN") }, enabled = !busy && !locked,
                        visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = if (state.status?.pin_policy?.requireNumeric != false) KeyboardType.NumberPassword else KeyboardType.Password),
                        singleLine = true, modifier = Modifier.fillMaxWidth())
                    Button(onClick = { val value = pin.toCharArray(); val confirmation = confirm.toCharArray(); pin = ""; confirm = ""; onPin(value, confirmation) },
                        enabled = !busy && !locked && pin.isNotEmpty() && (!creating || confirm.isNotEmpty()) && (state.status?.remaining_attempts ?: 0) > 0,
                        modifier = Modifier.fillMaxWidth()) { Text(if (creating) "Create PIN and enroll phone" else "Verify PIN and enroll phone") }
                    TextButton(onClick = { onRefresh(false) }, enabled = !busy) { Text("Refresh phone status") }
                }
                EnrollmentStage.Unknown -> {
                    Text("Your PIN will not be sent again when checking status.")
                    Button(onClick = { onRefresh(false) }, modifier = Modifier.fillMaxWidth()) { Text("Check enrollment status") }
                    if (state.receiptMissing) TextButton(onClick = { onRefresh(true) }) { Text("Refresh current phone status") }
                }
                EnrollmentStage.Trusted -> {
                    Text("The server confirms this phone is enrolled. Review the TV again before approving it. If its code expired, request a new code on the TV.")
                    Button(onClick = onFinished, modifier = Modifier.fillMaxWidth()) { Text("Return to TV review") }
                }
                EnrollmentStage.Unavailable -> {
                    Text("You can still choose Use username and password on the TV.")
                    Button(onClick = { onRefresh(false) }, modifier = Modifier.fillMaxWidth()) { Text("Refresh phone status") }
                }
                EnrollmentStage.Loading, EnrollmentStage.Submitting -> {
                    CircularProgressIndicator()
                    Text(if (state.stage == EnrollmentStage.Submitting) "Enrolling this phone…" else "Checking phone enrollment…")
                }
                EnrollmentStage.Idle -> Unit
            }
            if (!busy && state.stage != EnrollmentStage.Trusted) {
                TextButton(onClick = onNewCode) { Text("Enter a new TV code") }
            }
            if (busy) Text("You can return to Account. Any submitted enrollment can be checked when you reopen TV sign-in.", color = ModernBrowseTheme.Muted)
        }
    }
}
