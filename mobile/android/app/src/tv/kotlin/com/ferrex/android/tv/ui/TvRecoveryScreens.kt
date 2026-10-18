package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.ui.Alignment
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.auth.tv.TvAuthorizationSurface
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.auth.LoginRequiredReason
import com.ferrex.android.core.auth.LoginResult
import com.ferrex.android.core.auth.NoServerReason
import com.ferrex.android.core.auth.RecoverableFailureReason
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.tvfocus.TvAuthFocusTarget
import com.ferrex.android.core.tvfocus.TvAuthRecoveryPolicy
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusableButton
import com.ferrex.android.tv.ui.foundation.TvFocusableStyle
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.TvScaffold
import com.ferrex.android.tv.ui.foundation.TvTitle
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.theme.FerrexDesignTokens
import kotlinx.coroutines.launch
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job

/** Only the server form's presentation survives recreation; its request remains screen-owned. */
internal class TvServerConnectPresentation(initial: SessionState.NoServer) {
    var binding = initial
        private set
    var address by mutableStateOf(TextFieldValue(initial.previousServerUrl.orEmpty()))
    var message by mutableStateOf<String?>(null)
    var urlFocused by mutableStateOf(true)
    var busy by mutableStateOf(false)
        private set
    var actionFocus = TvFocusRestorer("server")
        private set
    private var request: Job? = null
    private var generation = 0L
    private var submittedAddress: String? = null
    private var restoredEditingValue: TextFieldValue? = null
    var selectionCorrection by mutableStateOf<TextFieldValue?>(null)
        private set

    val addressToSave: TextFieldValue
        get() = restoredEditingValue?.takeIf { it.text == address.text } ?: address

    fun prepareSelectionRestore() {
        if (urlFocused) restoredEditingValue = address.copy(composition = null)
    }

    fun userEditingStarted() {
        restoredEditingValue = null
        selectionCorrection = null
    }

    fun finishSelectionRestore(request: TextFieldValue) {
        if (selectionCorrection !== request) return
        val stillCurrent = urlFocused && !busy && address.text == request.text
        userEditingStarted()
        if (stillCurrent) address = address.copy(selection = request.selection, composition = null)
    }

    fun bind(current: SessionState.NoServer) {
        if (binding == current) return
        // A failed first check can add the attempted address to NoServer context.
        // This remains the same form visit, rather than a different server/reset scope.
        val completedContext = binding.reason == current.reason && binding.previousServerUrl == null &&
            submittedAddress != null && current.previousServerUrl == submittedAddress
        binding = current
        if (!completedContext) {
            cancel()
            address = TextFieldValue(current.previousServerUrl.orEmpty())
            message = null
            urlFocused = true
            actionFocus = TvFocusRestorer("server")
            submittedAddress = null
        }
    }

    fun edit(value: TextFieldValue) {
        if (address.text != value.text) {
            userEditingStarted()
            message = null
        } else {
            restoredEditingValue?.takeIf { it.selection != value.selection }?.let {
                // The recreated IME can reset selection after receiving the saved range.
                // First admit its initialized value, then update the connected editor once.
                selectionCorrection = it
            }
        }
        address = value
    }

    fun connect(scope: CoroutineScope, onConnect: suspend (String) -> ConnectResult) {
        if (busy) return
        userEditingStarted()
        val attempt = ++generation
        val submitted = address.text
        submittedAddress = ServerConfig.normalize(submitted)
        busy = true
        message = null
        request = scope.launch {
            try {
                val result = onConnect(submitted)
                if (attempt != generation) return@launch
                message = when (result) {
                    is ConnectResult.Success -> if (result.setupStatus.canUsePasswordLogin) {
                        "Server reached. Sign in next."
                    } else {
                        "Server reached, but setup is not complete."
                    }
                    is ConnectResult.Error -> result.message
                }
                urlFocused = TvAuthRecoveryPolicy.afterServerConnectResult(result is ConnectResult.Success) == TvAuthFocusTarget.ServerUrl
            } finally {
                if (attempt == generation) busy = false
            }
        }
    }

    fun cancel() {
        userEditingStarted()
        generation++
        request?.cancel()
        request = null
        busy = false
    }
}

internal fun tvServerConnectSaver(current: SessionState.NoServer) = listSaver<TvServerConnectPresentation, Any>(
    save = { form ->
        listOf(
            form.binding.reason.name, form.binding.previousServerUrl.orEmpty(), form.binding.previousServerUrl != null,
            with(TextFieldValue.Saver) { save(form.addressToSave) }!!,
            if (form.busy) "Connection check was interrupted. Check the address and retry." else form.message.orEmpty(),
            form.busy || form.urlFocused,
            form.actionFocus.state.rememberedTarget("server", "server-actions")?.item.orEmpty(),
        )
    },
    restore = { saved ->
        val previous = (saved.getOrNull(1) as? String)?.takeIf { saved.getOrNull(2) == true }
        if (saved.getOrNull(0) != current.reason.name || previous != current.previousServerUrl) null else {
            TvServerConnectPresentation(current).apply {
                address = saved.getOrNull(3)?.let(TextFieldValue.Saver::restore) ?: address
                message = (saved.getOrNull(4) as? String)?.takeIf { it.isNotBlank() }
                urlFocused = saved.getOrNull(5) != false
                prepareSelectionRestore()
                (saved.getOrNull(6) as? String)?.takeIf { it in listOf("connect", "reset-connection") }
                    ?.let { actionFocus.record("server-actions", it) }
            }
        }
    },
)

@Composable
internal fun rememberTvServerConnectPresentation(state: SessionState.NoServer): TvServerConnectPresentation {
    val saver = remember(state) { tvServerConnectSaver(state) }
    return rememberSaveable(saver = saver) { TvServerConnectPresentation(state) }.also { it.bind(state) }
}

@Composable
private fun TvAccessScaffold(content: @Composable ColumnScope.() -> Unit) {
    TvAuthorizationSurface {
        TvScaffold(contentMaxWidth = 620.dp, scrollable = true, paintBackground = false, verticalArrangement = Arrangement.Top, content = content)
    }
}

@Composable
private fun TvAccessTitle(title: String, subtitle: String) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(title, style = MaterialTheme.typography.headlineMedium, color = ModernBrowseTheme.Text, textAlign = TextAlign.Center)
        Text(subtitle, style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted, textAlign = TextAlign.Center)
    }
    Spacer(Modifier.height(16.dp))
}

@Composable
fun TvLoadingScreen() {
    TvAccessScaffold {
        CircularProgressIndicator()
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xxl))
        Text(
            text = "Checking Ferrex session…",
            style = MaterialTheme.typography.headlineSmall,
            textAlign = TextAlign.Center,
        )
    }
}

@Composable
fun TvServerConnectScreen(
    state: SessionState.NoServer,
    onConnect: suspend (String) -> ConnectResult,
    onResetConnection: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val focusRequester = remember { FocusRequester() }
    val form = rememberTvServerConnectPresentation(state)
    val busy = form.busy
    DisposableEffect(form) { onDispose { form.cancel() } }
    val selectionCorrection = form.selectionCorrection
    LaunchedEffect(form, selectionCorrection) {
        selectionCorrection?.let { request ->
            // Let CoreTextField apply the IME's initial value before sending back the range.
            withFrameNanos { }
            form.finishSelectionRestore(request)
        }
    }

    LaunchedEffect(busy, form.urlFocused, state.reason, state.previousServerUrl) {
        if (!busy && form.urlFocused) {
            focusRequester.safeRequestFocus()
        }
    }

    fun connect() = form.connect(scope, onConnect)

    TvAccessScaffold {
        TvAccessTitle("Connect to Ferrex", serverSubcopy(state.reason))
        state.previousServerUrl?.let { Text("Current server: $it", style = MaterialTheme.typography.bodyLarge) }
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xxxl))
        OutlinedTextField(
            modifier = Modifier
                .fillMaxWidth()
                .focusRequester(focusRequester)
                .onFocusChanged { if (it.isFocused) form.urlFocused = true }
                .onPreviewKeyEvent {
                    if (it.type == KeyEventType.KeyDown) form.userEditingStarted()
                    false
                }
                .pointerInput(form) {
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                        form.userEditingStarted()
                    }
                }
                .tvFormTraversal()
                .tvSubmitOnEnter(
                    enabled = !busy,
                    includeDpadCenter = form.address.text.isNotBlank(),
                    onSubmit = { connect() },
                ),
            value = form.address,
            onValueChange = form::edit,
            label = { Text("Server URL, such as http://192.168.1.100:3000") },
            singleLine = true,
            enabled = !busy,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { connect() }),
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
        TvActionPanel(
            actions = listOf(
                TvActionPanelAction(
                    key = "connect",
                    label = "Retry / Connect",
                    role = TvActionRole.Retry,
                    enabled = !busy && form.address.text.isNotBlank(),
                    busy = busy,
                    onSelect = { connect() },
                ),
                TvActionPanelAction(
                    key = "reset-connection",
                    label = "Reset connection",
                    role = TvActionRole.SettingsExit,
                    onSelect = onResetConnection,
                ),
            ),
            focusRestorer = form.actionFocus,
            surfaceKey = "server-actions",
            autoFocus = !form.urlFocused,
            onFocusWithinChanged = {
                if (it) {
                    form.userEditingStarted()
                    form.urlFocused = false
                }
            },
            buttonMaxWidth = FerrexDesignTokens.Tv.FormActionMaxWidth,
        )
        TvMessage(form.message)
    }
}

@Composable
fun TvLoginScreen(
    state: SessionState.NeedsLogin,
    onLogin: suspend (String, String) -> LoginResult,
    onRetry: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    onPhoneSignIn: (() -> Unit)? = null,
) {
    val isFatal = state.reason == LoginRequiredReason.SetupRequired ||
        state.reason == LoginRequiredReason.RegistrationClosed
    val firstFocus = remember { FocusRequester() }
    val passwordFocus = remember { FocusRequester() }
    val scope = rememberCoroutineScope()
    var username by rememberSaveable(state.serverUrl) { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var message by remember(state.reason) { mutableStateOf<String?>(loginReasonCopy(state.reason)) }
    var busy by remember { mutableStateOf(false) }
    var loginFocusTarget by remember(state.reason, isFatal) {
        mutableStateOf<TvAuthFocusTarget?>(TvAuthRecoveryPolicy.initialLoginFocusTarget(isFatal))
    }

    fun requestLoginFocus(target: TvAuthFocusTarget?) {
        when (target) {
            TvAuthFocusTarget.Username -> firstFocus.safeRequestFocus()
            TvAuthFocusTarget.Password -> passwordFocus.safeRequestFocus()
            TvAuthFocusTarget.ServerUrl,
            TvAuthFocusTarget.RecoveryActions,
            null -> Unit
        }
    }

    LaunchedEffect(busy, loginFocusTarget, state.reason, isFatal) {
        if (!busy) {
            requestLoginFocus(loginFocusTarget)
        }
    }

    fun login() {
        if (busy) return
        scope.launch {
            busy = true
            message = null
            val result = onLogin(username, password)
            when (result) {
                is LoginResult.Success -> message = if (result.requiresPinSetup) {
                    "Signed in. PIN setup is required before PIN sign-in is available."
                } else {
                    "Signed in."
                }
                is LoginResult.Error -> message = result.message
            }
            loginFocusTarget = TvAuthRecoveryPolicy.afterLoginResult(
                succeeded = result is LoginResult.Success,
                username = username,
                password = password,
            )
            busy = false
        }
    }

    TvAccessScaffold {
        TvAccessTitle(if (isFatal) "Server action required" else "Sign in", "Current server: ${state.serverUrl}")
        Text(
            text = if (isFatal) setupCopy(state.reason) else "Use your Ferrex username and password.",
            style = MaterialTheme.typography.bodyLarge,
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xxxl))
        if (!isFatal) {
            OutlinedTextField(
                modifier = Modifier
                    .fillMaxWidth()
                    .focusRequester(firstFocus)
                    .tvFormTraversal()
                    .tvSubmitOnEnter(
                        enabled = !busy,
                        includeDpadCenter = username.isNotBlank(),
                        onSubmit = { passwordFocus.safeRequestFocus() },
                    ),
                value = username,
                onValueChange = { username = it },
                label = { Text("Username") },
                singleLine = true,
                enabled = !busy,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Next),
                keyboardActions = KeyboardActions(onNext = { passwordFocus.safeRequestFocus() }),
            )
            Spacer(Modifier.height(FerrexDesignTokens.Space.Lg))
            OutlinedTextField(
                modifier = Modifier
                    .fillMaxWidth()
                    .focusRequester(passwordFocus)
                    .tvFormTraversal()
                    .tvSubmitOnEnter(
                        enabled = !busy,
                        includeDpadCenter = username.isNotBlank() && password.isNotBlank(),
                        onSubmit = { login() },
                    ),
                value = password,
                onValueChange = { password = it },
                label = { Text("Password") },
                singleLine = true,
                enabled = !busy,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { login() }),
            )
            Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
            TvFocusableButton(
                label = "Sign in",
                enabled = !busy && username.isNotBlank() && password.isNotBlank(),
                style = TvFocusableStyle.Primary,
                onClick = { login() },
                modifier = Modifier.fillMaxWidth(),
            ) {
                if (busy) {
                    CircularProgressIndicator(
                        modifier = Modifier
                            .padding(end = FerrexDesignTokens.Space.Sm)
                            .size(FerrexDesignTokens.Space.Xxl),
                        strokeWidth = FerrexDesignTokens.Focus.TvRestingBorder,
                    )
                }
                Text("Sign in", style = MaterialTheme.typography.titleMedium)
            }
        }
        onPhoneSignIn?.let { action ->
            Spacer(Modifier.height(12.dp))
            TvFocusableButton("Sign in with your phone", onClick = action, modifier = Modifier.fillMaxWidth())
        }
        TvRecoveryActions(
            screenKey = "login",
            includeRetry = true,
            autoFocus = isFatal,
            onRetry = onRetry,
            onSignOut = onSignOut,
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onOpenDiagnostics = onOpenDiagnostics,
        )
        TvMessage(message)
    }
}

@Composable
fun TvRecoverableScreen(
    state: SessionState.RecoverableFailure,
    onRetry: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    TvAccessScaffold {
        TvAccessTitle(if (state.storageError != null) "Sign-in changes not saved" else recoverableTitle(state.reason), "Current server: ${state.serverUrl}")
        Text(state.storageError ?: recoverableCopy(state.reason), style = MaterialTheme.typography.titleLarge)
        TvRecoveryActions(
            screenKey = "recovery",
            includeRetry = true,
            autoFocus = true,
            onRetry = onRetry,
            onSignOut = onSignOut,
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onOpenDiagnostics = onOpenDiagnostics,
        )
    }
}

@Composable
private fun TvRecoveryActions(
    screenKey: String,
    includeRetry: Boolean = true,
    autoFocus: Boolean,
    focusRestorer: TvFocusRestorer? = null,
    onRetry: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val restorer = focusRestorer ?: rememberTvFocusRestorer(screenKey)
    Spacer(Modifier.height(FerrexDesignTokens.Space.ScreenTvVertical))
    TvActionPanel(
        title = "Recovery actions",
        actions = buildList {
            if (includeRetry) {
                add(
                    TvActionPanelAction(
                        key = "retry",
                        label = "Retry",
                        role = TvActionRole.Retry,
                        onSelect = onRetry,
                    ),
                )
            }
            add(
                TvActionPanelAction(
                    key = "sign-out",
                    label = "Sign out",
                    role = TvActionRole.Recovery,
                    onSelect = onSignOut,
                ),
            )
            add(
                TvActionPanelAction(
                    key = "change-server",
                    label = "Change server",
                    role = TvActionRole.SettingsExit,
                    onSelect = onChangeServer,
                ),
            )
            add(
                TvActionPanelAction(
                    key = "reset-connection",
                    label = "Reset connection",
                    role = TvActionRole.Destructive,
                    onSelect = onResetConnection,
                ),
            )
            add(
                TvActionPanelAction(
                    key = "diagnostics",
                    label = "Diagnostics / Export diagnostics",
                    role = TvActionRole.SettingsExit,
                    onSelect = onOpenDiagnostics,
                ),
            )
        },
        focusRestorer = restorer,
        surfaceKey = "recovery-actions",
        autoFocus = autoFocus,
    )
}

@Composable
private fun TvMessage(message: String?) {
    message?.let {
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
        Text(
            text = it,
            style = MaterialTheme.typography.titleMedium,
            color = MaterialTheme.colorScheme.primary,
            textAlign = TextAlign.Center,
        )
    }
}

private fun FocusRequester.safeRequestFocus() {
    runCatching { requestFocus() }
}

@Composable
private fun Modifier.tvFormTraversal(): Modifier {
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    val density = androidx.compose.ui.platform.LocalDensity.current
    val ime = androidx.compose.foundation.layout.WindowInsets.ime
    return onPreviewKeyEvent { event ->
        val direction = when (event.key) {
            Key.DirectionDown -> androidx.compose.ui.focus.FocusDirection.Next
            Key.DirectionUp -> androidx.compose.ui.focus.FocusDirection.Previous
            else -> null
        }
        if (direction == null || ime.getBottom(density) > 0) false
        else when (event.type) {
            KeyEventType.KeyDown -> focus.moveFocus(direction)
            KeyEventType.KeyUp -> true
            else -> false
        }
    }
}

private fun Modifier.tvSubmitOnEnter(
    enabled: Boolean,
    includeDpadCenter: Boolean = false,
    onSubmit: () -> Unit,
): Modifier = if (!enabled) {
    this
} else {
    onPreviewKeyEvent { event ->
        if (!event.key.isTvSubmitKey(includeDpadCenter)) return@onPreviewKeyEvent false
        when (event.type) {
            KeyEventType.KeyDown -> true
            KeyEventType.KeyUp -> {
                onSubmit()
                true
            }
            else -> false
        }
    }
}

private fun Key.isTvSubmitKey(includeDpadCenter: Boolean): Boolean =
    this == Key.Enter ||
        this == Key.NumPadEnter ||
        (includeDpadCenter && this == Key.DirectionCenter)

private fun serverSubcopy(reason: NoServerReason): String = when (reason) {
    NoServerReason.FirstInstall -> "Enter the server address for this TV."
    NoServerReason.ResetConnection -> "Connection data was reset without requiring an OS app-data wipe."
    NoServerReason.ChangeServer -> "Choose a different server. The saved URL changes only after a successful check."
}

private fun loginReasonCopy(reason: LoginRequiredReason): String? = when (reason) {
    LoginRequiredReason.NoSavedSession -> null
    LoginRequiredReason.SignedOut -> "Signed out locally."
    LoginRequiredReason.SessionExpired -> "Session expired. Sign in again or use a recovery action."
    LoginRequiredReason.SessionRevoked -> "Session was revoked or could not be refreshed."
    LoginRequiredReason.RefreshFailed -> "Refresh failed because saved tokens were not usable."
    LoginRequiredReason.SetupRequired -> "This server still needs first-run setup."
    LoginRequiredReason.RegistrationClosed -> "This server is not accepting Android account setup."
    LoginRequiredReason.ChangedServer -> "Server changed. Sign in to continue."
}

private fun setupCopy(reason: LoginRequiredReason): String = when (reason) {
    LoginRequiredReason.SetupRequired -> "Complete setup through the supported server path, then retry. This TV app does not create an admin account."
    LoginRequiredReason.RegistrationClosed -> "Ask your server administrator to create or enable an account."
    else -> "Sign in is unavailable until the server is ready."
}

private fun recoverableTitle(reason: RecoverableFailureReason): String = when (reason) {
    RecoverableFailureReason.ServerUnreachable -> "Server unreachable"
    RecoverableFailureReason.ValidationUnavailable -> "Validation unavailable"
    RecoverableFailureReason.RefreshUnavailable -> "Refresh unavailable"
    RecoverableFailureReason.InvalidServerResponse -> "Server response changed"
}

private fun recoverableCopy(reason: RecoverableFailureReason): String = when (reason) {
    RecoverableFailureReason.ServerUnreachable -> "Saved tokens and server URL were preserved. Protected TV screens are closed until the session validates."
    RecoverableFailureReason.ValidationUnavailable -> "Ferrex could not validate the restored session. Retry, sign out, change server, or reset connection."
    RecoverableFailureReason.RefreshUnavailable -> "Ferrex could not refresh the session right now. Recovery actions are D-pad reachable."
    RecoverableFailureReason.InvalidServerResponse -> "Ferrex reached the server but could not understand the auth response. Retry after updating or recover locally."
}
