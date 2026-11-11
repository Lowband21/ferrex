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
import com.ferrex.android.core.api.SetupStatus
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.auth.LoginResult
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
import com.ferrex.presentation.core.SignedOutReason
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
    view: ConnectionView?,
    currentServer: String?,
    onConnect: suspend (String) -> ConnectResult,
    onResetConnection: () -> Unit,
    onCancel: (() -> Unit)? = null,
) {
    val scope = rememberCoroutineScope()
    var serverUrl by rememberSaveable(currentServer) { mutableStateOf(currentServer.orEmpty()) }
    var message by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }

    fun connect() {
        if (busy || serverUrl.isBlank()) return
        scope.launch {
            busy = true
            message = null
            when (val result = onConnect(serverUrl)) {
                is ConnectResult.Success -> message = "Server saved. Checking it…"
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
            text = serverPickerCopy(view),
            style = MaterialTheme.typography.bodyLarge,
        )
        currentServer?.let {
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
        onCancel?.let { cancel -> TextButton(onClick = cancel, enabled = !busy) { Text("Cancel") } }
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
    view: ConnectionView,
    server: String,
    setup: SetupStatus?,
    onLogin: suspend (String, String) -> LoginResult,
    onRetry: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val isFatal = setup?.canUsePasswordLogin == false
    val scope = rememberCoroutineScope()
    var username by rememberSaveable(server) { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var message by remember(view.status) { mutableStateOf(signInNotice(view)) }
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
            text = "Current server: $server",
            style = MaterialTheme.typography.bodyMedium,
        )
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Lg),
            text = if (isFatal) setupCopy(setup) else "Use your Ferrex username and password.",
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
            key = server to view.status.key,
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
    view: ConnectionView,
    server: String?,
    onRetry: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    PhoneSurface {
        Text(
            text = view.status.short,
            style = MaterialTheme.typography.headlineLarge,
            color = MaterialTheme.colorScheme.primary,
        )
        server?.let {
            Text(
                modifier = Modifier.padding(top = FerrexDesignTokens.Space.Md),
                text = "Current server: $it",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Lg),
            text = view.status.detail,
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
    key: Pair<String, String>,
    includeRetry: Boolean,
    enabled: Boolean,
    onRetry: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    var expanded by rememberSaveable(key.first, key.second) { mutableStateOf(false) }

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

/** The lifecycle's copy for the picker: why no server is chosen, or what Change server does. */
internal fun serverPickerCopy(view: ConnectionView?): String = if (view?.state is ConnectionState.NoServer) view.status.detail
    else view?.actions?.firstOrNull { it.kind == ConnectionActionKind.CHANGE_SERVER }?.detail?.en ?: "Enter your server URL to start."

/** Why the login flow shows, in the lifecycle's copy; nothing for a first sign-in. */
internal fun signInNotice(view: ConnectionView): String? = view.status.detail.takeUnless {
    (view.state as? ConnectionState.SignedOut)?.reason == SignedOutReason.NO_SESSION
}

/** The login flow's facts from the probe's setup status. */
internal fun setupCopy(setup: SetupStatus?): String = when {
    setup?.needsSetup == true -> "Complete setup on the server, then retry here."
    setup?.hasAdmin == false -> "Ask an administrator to create or enable your account."
    else -> "Sign in is unavailable until the server is ready."
}
