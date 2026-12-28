package com.ferrex.android.ui.recovery

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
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
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.ConnectionAction
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
import com.ferrex.presentation.core.SignedOutReason
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusCard
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.role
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
    onAction: (ConnectionActionKind) -> Unit,
    onCancel: (() -> Unit)? = null,
    offered: com.ferrex.android.core.connection.ConnectionOffer? = null,
    lookingUp: Boolean = false,
) {
    val scope = rememberCoroutineScope()
    var serverUrl by rememberSaveable(currentServer, offered?.revision) { mutableStateOf(offered?.text ?: currentServer.orEmpty()) }
    var message by remember(currentServer, offered?.revision) { mutableStateOf<String?>(null) }
    var busy by remember(currentServer, offered?.revision) { mutableStateOf(false) }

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
                text = "Current server: ${com.ferrex.android.core.api.ServerConfig.label(it)}",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        OutlinedTextField(
            modifier = Modifier
                .fillMaxWidth()
                .padding(top = FerrexDesignTokens.Space.Xxxl),
            value = serverUrl,
            onValueChange = { serverUrl = it },
            label = { Text("Server address or connection link") },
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
            Text(if (lookingUp) "Looking up…" else "Connect")
        }
        // This editor is the Change server executor: the lifecycle's other actions still apply.
        ConnectionActions(view?.actions.orEmpty().filter { it.kind != ConnectionActionKind.CHANGE_SERVER }, !busy, onAction)
        onCancel?.let { cancel ->
            androidx.activity.compose.BackHandler(enabled = !busy || lookingUp, onBack = cancel)
            TextButton(onClick = cancel, enabled = !busy || lookingUp) { Text("Cancel") }
        }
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
    /** Why the host ended the session this flow replaces, shown first. */
    notice: String?,
    onLogin: suspend (String, String, String, Boolean) -> LoginResult,
    proposedDeviceName: String = "Android phone",
    onDeviceNameChanged: (String) -> Unit = {},
    onRefreshSetup: () -> Unit,
    onAction: (ConnectionActionKind) -> Unit,
) {
    val isFatal = setup?.canUsePasswordLogin == false
    val scope = rememberCoroutineScope()
    var name by rememberSaveable(server) { mutableStateOf(proposedDeviceName) }
    var username by rememberSaveable(server) { mutableStateOf("") }
    val form = remember(server, setup?.oidcPlayerUrl) { com.ferrex.android.ui.recovery.SignInForm(setup?.oidcPlayerUrl) }
    val browser = androidx.compose.ui.platform.LocalUriHandler.current
    var message by remember(view.status, notice) { mutableStateOf(notice ?: signInNotice(view)) }
    var busy by remember { mutableStateOf(false) }

    fun login() {
        if (busy || !form.ready(username)) return
        scope.launch {
            busy = true
            message = null
            onDeviceNameChanged(name.trim().ifEmpty { proposedDeviceName })
            when (val result = form.submit(username, onLogin)) {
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
            text = if (isFatal) setupCopy(setup) else form.instruction,
            style = MaterialTheme.typography.bodyLarge,
        )
        if (!isFatal) {
            OutlinedTextField(value=name,onValueChange={name=it.take(128)},label={Text("Name this device")},singleLine=true,enabled=!busy,modifier=Modifier.fillMaxWidth().padding(top=16.dp))
            if (!form.provider && !form.challenged) OutlinedTextField(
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
                value = form.entry,
                onValueChange = { form.entry = it },
                label = { Text(form.label) },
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
                enabled = !busy && form.ready(username),
                onClick = { login() },
            ) {
                if (busy) CircularProgressIndicator(modifier = Modifier.padding(end = FerrexDesignTokens.Space.Md))
                Text("Sign in")
            }
            if (form.provider) form.playerUrl?.let { url ->
                TextButton(enabled = !busy, onClick = {
                    runCatching { browser.openUri(url) }.onFailure { message = "Open the address above in a browser." }
                }) { Text("Open browser") }
            }
            if (form.playerUrl != null || form.challenged) {
                TextButton(enabled = !busy, onClick = { form.switchMethod(); message = null }) { Text(form.switchLabel) }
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
        // The login flow's own check of the server's setup; not a connection recovery action.
        if (isFatal) FerrexActionButton(label = "Check again", role = FerrexActionRole.Retry, enabled = !busy,
            onClick = onRefreshSetup, modifier = Modifier.fillMaxWidth().padding(top = FerrexDesignTokens.Space.Md))
        ConnectionActions(view.actions, !busy, onAction)
    }
}

@Composable
fun PhoneRecoverableScreen(
    view: ConnectionView,
    server: String?,
    onAction: (ConnectionActionKind) -> Unit,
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
                text = "Current server: ${com.ferrex.android.core.api.ServerConfig.label(it)}",
                style = MaterialTheme.typography.bodyMedium,
            )
        }
        Text(
            modifier = Modifier.padding(top = FerrexDesignTokens.Space.Lg),
            text = view.status.detail,
            style = MaterialTheme.typography.bodyLarge,
        )
        ConnectionActions(view.actions, onAction = onAction)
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

/** The lifecycle's recovery actions (D6): its list, order, copy and availability; the style is native. */
@Composable
internal fun ConnectionActions(actions: List<ConnectionAction>, enabled: Boolean = true, onAction: (ConnectionActionKind) -> Unit) {
    if (actions.isEmpty()) return
    Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
    actions.forEach { action ->
        val disabled = action.availability as? Availability.Disabled
        FerrexActionButton(
            label = disabled?.reason?.en ?: action.label.en,
            role = action.kind.role(),
            enabled = enabled && disabled == null,
            onClick = { onAction(action.kind) },
            modifier = Modifier.fillMaxWidth().padding(top = FerrexDesignTokens.Space.Sm),
        )
    }
}

/** The lifecycle's copy for the picker: why no server is chosen, or what Change server does. */
internal fun serverPickerCopy(view: ConnectionView?): String = if (view?.state is ConnectionState.NoServer) view.status.detail
    else view?.actions?.firstOrNull { it.kind == ConnectionActionKind.CHANGE_SERVER }?.detail?.en ?: "Enter a server address or Ferrex connection link to start."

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
