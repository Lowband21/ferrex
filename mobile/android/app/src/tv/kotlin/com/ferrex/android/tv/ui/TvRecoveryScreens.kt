package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.background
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
import com.ferrex.android.core.auth.LoginResult
import com.ferrex.android.core.api.SetupStatus
import com.ferrex.android.ui.recovery.serverPickerCopy
import com.ferrex.android.ui.recovery.signInNotice
import com.ferrex.presentation.core.Availability
import com.ferrex.presentation.core.ConnectionAction
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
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

/** Where the sign-in form puts focus; the recovery actions panel focuses itself. */
private enum class TvAuthFocusTarget { Username, Password, RecoveryActions }

/** The server form's context: the lifecycle's state copy key and the current server. */
internal data class TvServerForm(val reason: String, val previousServerUrl: String?)

/** Only the server form's presentation survives recreation; its request remains screen-owned. */
internal class TvServerConnectPresentation(initial: TvServerForm) {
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

    fun bind(current: TvServerForm) {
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
                    is ConnectResult.Success -> "Server saved. Checking it…"
                    is ConnectResult.Error -> result.message
                }
                // A failed check puts focus back on the address.
                urlFocused = result !is ConnectResult.Success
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

internal fun tvServerConnectSaver(current: TvServerForm) = listSaver<TvServerConnectPresentation, Any>(
    save = { form ->
        listOf(
            form.binding.reason, form.binding.previousServerUrl.orEmpty(), form.binding.previousServerUrl != null,
            with(TextFieldValue.Saver) { save(form.addressToSave) }!!,
            if (form.busy) "Connection check was interrupted. Check the address and retry." else form.message.orEmpty(),
            form.busy || form.urlFocused,
            form.actionFocus.state.rememberedTarget("server", "server-actions")?.item.orEmpty(),
        )
    },
    restore = { saved ->
        val previous = (saved.getOrNull(1) as? String)?.takeIf { saved.getOrNull(2) == true }
        if (saved.getOrNull(0) != current.reason || previous != current.previousServerUrl) null else {
            TvServerConnectPresentation(current).apply {
                address = saved.getOrNull(3)?.let(TextFieldValue.Saver::restore) ?: address
                message = (saved.getOrNull(4) as? String)?.takeIf { it.isNotBlank() }
                urlFocused = saved.getOrNull(5) != false
                prepareSelectionRestore()
                (saved.getOrNull(6) as? String)?.takeIf { it.isNotBlank() }?.let { actionFocus.record("server-actions", it) }
            }
        }
    },
)

@Composable
internal fun rememberTvServerConnectPresentation(state: TvServerForm): TvServerConnectPresentation {
    val saver = remember(state) { tvServerConnectSaver(state) }
    return rememberSaveable(saver = saver) { TvServerConnectPresentation(state) }.also { it.bind(state) }
}

@Composable
private fun TvAccessScaffold(content: @Composable ColumnScope.() -> Unit) {
    TvAuthorizationSurface {
        TvScaffold(
            contentMaxWidth = 620.dp,
            horizontalPadding = TvCompactGeometry.pageSideInset,
            verticalPadding = TvCompactGeometry.pageVerticalInset,
            scrollable = true,
            paintBackground = false,
            verticalArrangement = Arrangement.Top,
            content = content,
        )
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
    view: ConnectionView?,
    currentServer: String?,
    onConnect: suspend (String) -> ConnectResult,
    onAction: (ConnectionActionKind) -> Unit,
    onCancel: (() -> Unit)? = null,
    lookingUp: Boolean = false,
    phoneSetup: com.ferrex.android.core.connection.TvPhoneSetup.State = com.ferrex.android.core.connection.TvPhoneSetup.State(),
) {
    // Keyed on the screen's reason, not the status: a check in flight flips the status, and the
    // form (its draft and an in-flight Connect) belongs to the visit.
    val state = TvServerForm((view?.state as? ConnectionState.NoServer)?.reason?.name ?: "picker", currentServer)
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
    onCancel?.let { cancel ->
        androidx.activity.compose.BackHandler(enabled = !busy || lookingUp, onBack = cancel)
    }

    TvAccessScaffold {
        TvAccessTitle("Connect to Ferrex", serverPickerCopy(view))
        state.previousServerUrl?.let { Text("Current server: ${com.ferrex.android.core.api.ServerConfig.label(it)}", style = MaterialTheme.typography.bodyLarge) }
        // Above the field: the panel is not focusable, so focus scrolling would never reveal it below.
        TvPhoneSetupPanel(phoneSetup)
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
            label = { Text("Server address or connection link") },
            singleLine = true,
            enabled = !busy,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { connect() }),
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
        TvActionPanel(
            // This editor is the Change server executor: the lifecycle's other actions follow Connect.
            actions = listOf(TvActionPanelAction(key = "connect", label = if (lookingUp) "Looking up…" else "Retry / Connect", role = TvActionRole.Retry,
                enabled = !busy && form.address.text.isNotBlank(), busy = busy, onSelect = { connect() })) +
                tvConnectionActions(view?.actions.orEmpty().filter { it.kind != ConnectionActionKind.CHANGE_SERVER }, !busy, onAction) +
                listOfNotNull(onCancel?.let { TvActionPanelAction("cancel", "Cancel", TvActionRole.SettingsExit, enabled = !busy || lookingUp, onSelect = it) }),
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
    view: ConnectionView,
    server: String,
    setup: SetupStatus?,
    /** Why the host ended the session this flow replaces, shown first. */
    notice: String?,
    onLogin: suspend (String, String, String, Boolean) -> LoginResult,
    proposedDeviceName: String = "Android TV",
    onDeviceNameChanged: (String) -> Unit = {},
    onRefreshSetup: () -> Unit,
    onAction: (ConnectionActionKind) -> Unit,
    onPhoneSignIn: (() -> Unit)? = null,
) {
    val isFatal = setup?.canUsePasswordLogin == false
    val reason = view.status.key
    val firstFocus = remember { FocusRequester() }
    val passwordFocus = remember { FocusRequester() }
    val scope = rememberCoroutineScope()
    var name by rememberSaveable(server) {mutableStateOf(proposedDeviceName)}
    var username by rememberSaveable(server) { mutableStateOf("") }
    val form = remember(server, setup?.oidcPlayerUrl) { com.ferrex.android.ui.recovery.SignInForm(setup?.oidcPlayerUrl) }
    var message by remember(reason, notice) { mutableStateOf(notice ?: signInNotice(view)) }
    var busy by remember { mutableStateOf(false) }
    var loginFocusTarget by remember(reason, isFatal) {
        // A server that needs setup has no form: focus starts on the actions.
        mutableStateOf<TvAuthFocusTarget?>(if (isFatal) TvAuthFocusTarget.RecoveryActions else TvAuthFocusTarget.Username)
    }

    fun requestLoginFocus(target: TvAuthFocusTarget?) {
        when (target) {
            TvAuthFocusTarget.Username -> firstFocus.safeRequestFocus()
            TvAuthFocusTarget.Password -> passwordFocus.safeRequestFocus()
            TvAuthFocusTarget.RecoveryActions,
            null -> Unit
        }
    }

    LaunchedEffect(busy, loginFocusTarget, reason, isFatal) {
        if (!busy) {
            requestLoginFocus(loginFocusTarget)
        }
    }

    fun login() {
        if (busy || !form.ready(username)) return
        scope.launch {
            busy = true
            message = null
            onDeviceNameChanged(name.trim().ifEmpty {proposedDeviceName})
            val result = form.submit(username, onLogin)
            when (result) {
                is LoginResult.Success -> message = if (result.requiresPinSetup) {
                    "Signed in. PIN setup is required before PIN sign-in is available."
                } else {
                    "Signed in."
                }
                is LoginResult.Error -> message = result.message
            }
            // A failed sign-in returns focus to the first field still needed.
            loginFocusTarget = when {
                result is LoginResult.Success -> null
                !form.provider && !form.challenged && username.isBlank() -> TvAuthFocusTarget.Username
                else -> TvAuthFocusTarget.Password
            }
            busy = false
        }
    }

    TvAccessScaffold {
        TvAccessTitle(if (isFatal) "Server action required" else "Sign in", "Current server: $server")
        Text(
            text = if (isFatal) setupCopy(setup) else form.instruction,
            style = MaterialTheme.typography.bodyLarge,
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xxxl))
        if (!isFatal) {
            OutlinedTextField(name,{name=it.take(128)},label={Text("Name this device")},singleLine=true,enabled=!busy,modifier=Modifier.fillMaxWidth().tvFormTraversal())
            Spacer(Modifier.height(FerrexDesignTokens.Space.Lg))
            if (!form.provider && !form.challenged) OutlinedTextField(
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
                        includeDpadCenter = form.ready(username),
                        onSubmit = { login() },
                    ),
                value = form.entry,
                onValueChange = { form.entry = it },
                label = { Text(form.label) },
                singleLine = true,
                enabled = !busy,
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { login() }),
            )
            Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
            TvFocusableButton(
                label = "Sign in",
                enabled = !busy && form.ready(username),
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
            if (form.playerUrl != null || form.challenged) {
                Spacer(Modifier.height(12.dp))
                TvFocusableButton(form.switchLabel, enabled = !busy, onClick = {
                    form.switchMethod()
                    message = null
                    loginFocusTarget = if (form.provider) TvAuthFocusTarget.Password else TvAuthFocusTarget.Username
                }, modifier = Modifier.fillMaxWidth())
            }
        }
        onPhoneSignIn?.let { action ->
            Spacer(Modifier.height(12.dp))
            TvFocusableButton("Sign in with your phone", onClick = action, modifier = Modifier.fillMaxWidth())
        }
        // The login flow's own check of the server's setup leads; it is not a connection recovery action.
        TvRecoveryActions("login", isFatal, view, onAction,
            listOfNotNull(TvActionPanelAction("check-setup", "Check again", TvActionRole.Retry, onSelect = onRefreshSetup).takeIf { isFatal }))
        TvMessage(message)
    }
}

@Composable
fun TvRecoverableScreen(
    view: ConnectionView,
    server: String?,
    onAction: (ConnectionActionKind) -> Unit,
) {
    TvAccessScaffold {
        TvAccessTitle(view.status.short, server?.let { "Current server: ${com.ferrex.android.core.api.ServerConfig.label(it)}" }.orEmpty())
        Text(view.status.detail, style = MaterialTheme.typography.titleLarge)
        TvRecoveryActions("recovery", autoFocus = true, view, onAction)
    }
}

/** The lifecycle's recovery actions (D6) after any [leading] native ones, in one focus panel. */
@Composable
internal fun TvRecoveryActions(
    screenKey: String,
    autoFocus: Boolean,
    view: ConnectionView,
    onAction: (ConnectionActionKind) -> Unit,
    leading: List<TvActionPanelAction> = emptyList(),
) {
    val actions = leading + tvConnectionActions(view.actions, onAction = onAction)
    if (actions.isEmpty()) return
    Spacer(Modifier.height(FerrexDesignTokens.Space.ScreenTvVertical))
    TvActionPanel(title = "Recovery actions", actions = actions, focusRestorer = rememberTvFocusRestorer(screenKey),
        surfaceKey = "recovery-actions", autoFocus = autoFocus)
}

/** The lifecycle's list, order, copy and availability; the role (style) is native. */
internal fun tvConnectionActions(actions: List<ConnectionAction>, enabled: Boolean = true,
    onAction: (ConnectionActionKind) -> Unit): List<TvActionPanelAction> = actions.map { action ->
    val disabled = action.availability as? Availability.Disabled
    // Retry is disabled only while a check runs; it stays focusable (pressing it changes nothing), so
    // focus never falls through to the next action, Sign out, during each check.
    val focusable = disabled == null || action.kind == ConnectionActionKind.RETRY
    TvActionPanelAction(
        key = action.kind.name.lowercase().replace('_', '-'),
        label = disabled?.reason?.en ?: action.label.en,
        role = when (action.kind) {
            ConnectionActionKind.RETRY -> TvActionRole.Retry
            ConnectionActionKind.SIGN_OUT -> TvActionRole.Recovery
            ConnectionActionKind.RESET_CONNECTION -> TvActionRole.Destructive
            else -> TvActionRole.SettingsExit
        },
        enabled = enabled && focusable,
        onSelect = { onAction(action.kind) },
    )
}

/** Not focusable: D-pad navigation stays on the address field and actions. */
@Composable
private fun TvPhoneSetupPanel(state: com.ferrex.android.core.connection.TvPhoneSetup.State) {
    val invite = state.invite
    val unavailable = state.unavailable
    when {
        state.phoneActive -> androidx.compose.foundation.layout.Row(
            Modifier.fillMaxWidth().padding(top = FerrexDesignTokens.Space.Xl),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterHorizontally),
        ) {
            CircularProgressIndicator(Modifier.size(28.dp))
            Text("Connecting with your phone…", style = MaterialTheme.typography.titleMedium, color = ModernBrowseTheme.Text)
        }
        invite != null -> androidx.compose.foundation.layout.Row(
            Modifier.fillMaxWidth().padding(top = FerrexDesignTokens.Space.Xl),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(24.dp),
        ) {
            com.ferrex.android.navigation.TvAuthorizationQr(invite, Modifier.size(168.dp).background(androidx.compose.ui.graphics.Color.White))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Set up with your phone", style = MaterialTheme.typography.titleLarge, color = ModernBrowseTheme.Text)
                Text("Scan this code with your phone’s camera. The phone needs the Ferrex app, a connected server and the same Wi-Fi as this TV.",
                    style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted)
            }
        }
        unavailable != null -> {
            Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))
            Text(unavailable, style = MaterialTheme.typography.bodyLarge, color = ModernBrowseTheme.Muted, textAlign = TextAlign.Center)
        }
    }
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

private fun setupCopy(setup: SetupStatus?): String = when {
    setup?.needsSetup == true -> "Complete setup through the supported server path, then retry. This TV app does not create an admin account."
    setup?.hasAdmin == false -> "Ask your server administrator to create or enable an account."
    else -> "Sign in is unavailable until the server is ready."
}
