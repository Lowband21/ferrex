package com.ferrex.android.ui.recovery

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.auth.LoginRequiredReason
import com.ferrex.android.core.auth.LoginResult
import com.ferrex.android.core.auth.NoServerReason
import com.ferrex.android.core.auth.RecoverableFailureReason
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusCard
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens
import kotlinx.coroutines.launch

internal object PhoneRecoveryPresentation {
    val VisibleBackActionLabel: String? = null

    fun statusTag(key: String): String = FerrexQaTags.namespaced("phone", "recovery", "status", key)

    fun statusDescription(title: String, body: String): String = "$title. $body"
}

@Composable
fun PhoneLoadingScreen() {
    PhoneSurface {
        CircularProgressIndicator()
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Xl),
            text = "Checking your Ferrex connection…",
            style = MaterialTheme.typography.titleMedium,
        )
    }
}

@Composable
fun PhoneServerConnectScreen(
    state: SessionState.NoServer,
    onConnect: suspend (String) -> ConnectResult,
    onResetConnection: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var serverUrl by rememberSaveable(state.previousServerUrl) { mutableStateOf(state.previousServerUrl.orEmpty()) }
    var message by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    fun connect() {
        if (busy || serverUrl.isBlank()) return
        scope.launch {
            busy = true
            message = null
            when (val result = onConnect(serverUrl)) {
                is ConnectResult.Success -> {
                    message = if (result.setupStatus.canUsePasswordLogin) {
                        "Server reached. Sign in with your Ferrex account."
                    } else {
                        "Server reached, but setup is not complete."
                    }
                }
                is ConnectResult.Error -> message = result.message
            }
            busy = false
        }
    }

    PhoneSurface {
        Text(
            text = "Connect to Ferrex",
            style = MaterialTheme.typography.headlineLarge,
            color = MaterialTheme.colorScheme.primary,
        )
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Md),
            text = when (state.reason) {
                NoServerReason.FirstInstall -> "Enter your server URL to start."
                NoServerReason.ResetConnection -> "Connection data was reset. Enter a server URL to continue."
                NoServerReason.ChangeServer -> "Choose a different Ferrex server. Your saved URL changes only after this check succeeds."
            },
            style = MaterialTheme.typography.bodyLarge,
        )
        state.previousServerUrl?.let {
            Text(
                modifier = Modifier.padding(top = FerrexDesignTokens.Space.Md),
                text = "Current server: $it",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        OutlinedTextField(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = FerrexDesignTokens.Space.Xxxl),
            value = serverUrl,
            onValueChange = { serverUrl = it },
            label = { Text("Server URL, such as http://192.168.1.100:3000") },
            singleLine = true,
            enabled = !busy,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { connect() }),
        )
        FerrexActionButton(
            label = "Connect",
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = FerrexDesignTokens.Space.Xl),
            role = FerrexActionRole.Retry,
            enabled = !busy && serverUrl.isNotBlank(),
            onClick = { connect() },
        ) {
            if (busy) CircularProgressIndicator(modifier = Modifier.padding(end = FerrexDesignTokens.Space.Md))
            Text("Connect")
        }
        FerrexActionButton(
            label = "Reset connection",
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = FerrexDesignTokens.Space.Sm),
            role = FerrexActionRole.DestructiveReset,
            onClick = onResetConnection,
        )
        message?.let {
            FerrexStatusCard(
                modifier = Modifier.padding(top = FerrexDesignTokens.Space.Xl),
                title = "Connection status",
                body = it,
                tone = FerrexStatusTone.Primary,
                testTag = PhoneRecoveryPresentation.statusTag("connection"),
                contentDescription = PhoneRecoveryPresentation.statusDescription("Connection status", it),
            )
        }
    }
}

@Composable
fun PhoneLoginScreen(
    state: SessionState.NeedsLogin,
    onLogin: suspend (String, String) -> LoginResult,
    onRetry: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val isFatal = state.reason == LoginRequiredReason.SetupRequired ||
        state.reason == LoginRequiredReason.RegistrationClosed
    val scope = rememberCoroutineScope()
    var username by rememberSaveable(state.serverUrl) { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var message by remember(state.reason) { mutableStateOf<String?>(loginReasonCopy(state.reason)) }
    var busy by remember { mutableStateOf(false) }

    fun login() {
        if (busy || username.isBlank() || password.isEmpty()) return
        scope.launch {
            busy = true
            message = null
            val submittedPassword = password
            password = ""
            when (val result = onLogin(username, submittedPassword)) {
                is LoginResult.Success -> {
                    message = if (result.requiresPinSetup) {
                        "Signed in. This server requires PIN setup before PIN sign-in can be used."
                    } else {
                        "Signed in."
                    }
                }
                is LoginResult.Error -> message = result.message
            }
            busy = false
        }
    }

    PhoneSurface {
        Text(
            text = if (isFatal) "Server action required" else "Sign in",
            style = MaterialTheme.typography.headlineLarge,
            color = MaterialTheme.colorScheme.primary,
        )
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Md),
            text = "Current server: ${state.serverUrl}",
            style = MaterialTheme.typography.bodyMedium,
        )
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Lg),
            text = if (isFatal) setupCopy(state.reason) else "Use your Ferrex username and password.",
            style = MaterialTheme.typography.bodyLarge,
        )
        if (!isFatal) {
            OutlinedTextField(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = FerrexDesignTokens.Space.Xxxl),
                value = username,
                onValueChange = { username = it },
                label = { Text("Username") },
                singleLine = true,
                enabled = !busy,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
            )
            OutlinedTextField(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = FerrexDesignTokens.Space.Md),
                value = password,
                onValueChange = { password = it },
                label = { Text("Password") },
                singleLine = true,
                enabled = !busy,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { login() }),
            )
            FerrexActionButton(
                label = "Sign in",
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = FerrexDesignTokens.Space.Xl),
                role = FerrexActionRole.Primary,
                enabled = !busy && username.isNotBlank() && password.isNotEmpty(),
                onClick = { login() },
            ) {
                if (busy) CircularProgressIndicator(modifier = Modifier.padding(end = FerrexDesignTokens.Space.Md))
                Text("Sign in")
            }
        }
        message?.let {
            FerrexStatusCard(
                modifier = Modifier.padding(top = FerrexDesignTokens.Space.Xl),
                title = "Sign-in status",
                body = it,
                tone = if (isFatal) FerrexStatusTone.Error else FerrexStatusTone.Secondary,
                testTag = PhoneRecoveryPresentation.statusTag("sign-in"),
                contentDescription = PhoneRecoveryPresentation.statusDescription("Sign-in status", it),
            )
        }
        LoginAssistance(
            state = state,
            includeRetry = isFatal,
            enabled = !busy,
            onRetry = onRetry,
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onOpenDiagnostics = onOpenDiagnostics,
        )
    }
}

@Composable
fun PhoneRecoverableScreen(
    state: SessionState.RecoverableFailure,
    onRetry: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    PhoneSurface {
        Text(
            text = if (state.storageError != null) "Sign-in changes not saved" else recoverableTitle(state.reason),
            style = MaterialTheme.typography.headlineLarge,
            color = MaterialTheme.colorScheme.primary,
        )
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Md),
            text = "Current server: ${state.serverUrl}",
            style = MaterialTheme.typography.bodyMedium,
        )
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Lg),
            text = state.storageError ?: recoverableCopy(state.reason),
            style = MaterialTheme.typography.bodyLarge,
        )
        RecoveryActions(
            onRetry = onRetry,
            onSignOut = onSignOut,
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onOpenDiagnostics = onOpenDiagnostics,
        )
    }
}

@Composable
private fun PhoneSurface(content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier = Modifier.fillMaxSize(),
        color = MaterialTheme.colorScheme.background,
    ) {
        Box(Modifier.fillMaxSize().safeDrawingPadding().imePadding(), contentAlignment = Alignment.TopCenter) {
        Column(
            modifier = Modifier
                .widthIn(max = 620.dp)
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 24.dp),
            horizontalAlignment = Alignment.Start,
            verticalArrangement = Arrangement.Center,
            content = content,
        )
        }
    }
}

@Composable
private fun LoginAssistance(
    state: SessionState.NeedsLogin,
    includeRetry: Boolean,
    enabled: Boolean,
    onRetry: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    var expanded by rememberSaveable(state.serverUrl, state.reason) { mutableStateOf(false) }

    Spacer(Modifier.height(FerrexDesignTokens.Space.Md))
    if (includeRetry) {
        FerrexActionButton(
            label = "Retry",
            role = FerrexActionRole.Retry,
            enabled = enabled,
            onClick = onRetry,
            modifier = Modifier.fillMaxWidth(),
        )
    }
    TextButton(onClick = onChangeServer, enabled = enabled) {
        Text("Change server")
    }
    TextButton(onClick = { expanded = !expanded }, enabled = enabled) {
        Text(if (expanded) "Hide sign-in help" else "Need help signing in?")
    }
    if (expanded) {
        FerrexActionButton(
            label = "Diagnostics",
            role = FerrexActionRole.Secondary,
            enabled = enabled,
            onClick = onOpenDiagnostics,
            modifier = Modifier.fillMaxWidth(),
        )
        FerrexActionButton(
            label = "Reset connection",
            role = FerrexActionRole.DestructiveReset,
            enabled = enabled,
            onClick = onResetConnection,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun RecoveryActions(
    includeRetry: Boolean = true,
    onRetry: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    Spacer(Modifier.height(FerrexDesignTokens.Space.Xxxl))
    if (includeRetry) {
        FerrexActionButton(
            label = "Retry",
            role = FerrexActionRole.Retry,
            onClick = onRetry,
            modifier = Modifier.fillMaxWidth(),
        )
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = FerrexDesignTokens.Space.Sm),
        horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
    ) {
        FerrexActionButton(
            label = "Sign out",
            role = FerrexActionRole.Secondary,
            onClick = onSignOut,
            modifier = Modifier.weight(1f),
        )
        FerrexActionButton(
            label = "Change server",
            role = FerrexActionRole.Secondary,
            onClick = onChangeServer,
            modifier = Modifier.weight(1f),
        )
    }
    FerrexActionButton(
        label = "Reset connection",
        role = FerrexActionRole.DestructiveReset,
        onClick = onResetConnection,
        modifier = Modifier.fillMaxWidth(),
    )
    FerrexActionButton(
        label = "Diagnostics",
        role = FerrexActionRole.Secondary,
        onClick = onOpenDiagnostics,
        modifier = Modifier.fillMaxWidth(),
    )
}

private fun loginReasonCopy(reason: LoginRequiredReason): String? = when (reason) {
    LoginRequiredReason.NoSavedSession,
    LoginRequiredReason.SignedOut,
    LoginRequiredReason.ChangedServer,
    LoginRequiredReason.SetupRequired,
    LoginRequiredReason.RegistrationClosed -> null
    LoginRequiredReason.SessionExpired -> "Your session expired. Sign in again."
    LoginRequiredReason.SessionRevoked -> "This session is no longer available. Sign in again."
    LoginRequiredReason.RefreshFailed -> "Sign in again to reconnect."
}

private fun setupCopy(reason: LoginRequiredReason): String = when (reason) {
    LoginRequiredReason.SetupRequired -> "Complete setup on the server, then retry here."
    LoginRequiredReason.RegistrationClosed -> "Ask an administrator to create or enable your account."
    else -> "Sign in is unavailable until the server is ready."
}

private fun recoverableTitle(reason: RecoverableFailureReason): String = when (reason) {
    RecoverableFailureReason.ServerUnreachable -> "Server unreachable"
    RecoverableFailureReason.ValidationUnavailable -> "Couldn't check your sign-in"
    RecoverableFailureReason.RefreshUnavailable -> "Couldn't reconnect"
    RecoverableFailureReason.InvalidServerResponse -> "Couldn't read the server response"
}

private fun recoverableCopy(reason: RecoverableFailureReason): String = when (reason) {
    RecoverableFailureReason.ServerUnreachable -> "Your connection is saved. Retry when the server is available."
    RecoverableFailureReason.ValidationUnavailable -> "We couldn't check your saved sign-in. Retry the connection or sign in again."
    RecoverableFailureReason.RefreshUnavailable -> "We couldn't reconnect right now. Retry or sign in again."
    RecoverableFailureReason.InvalidServerResponse -> "The server returned an unreadable response. Retry or check that the server and app are up to date."
}
