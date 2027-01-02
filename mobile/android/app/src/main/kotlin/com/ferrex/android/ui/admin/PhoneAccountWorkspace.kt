package com.ferrex.android.ui.admin

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.components.RereadAfterOutage
import android.content.Intent
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.mapSaver
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.BuildConfig
import com.ferrex.android.core.admin.*
import com.ferrex.android.core.browse.CatalogCommand
import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.browse.LibraryIndexTransport
import com.ferrex.android.ui.home.LibraryTypeChoice
import com.ferrex.android.ui.home.PersonalLibraries
import com.ferrex.android.ui.home.CatalogFeedback
import com.ferrex.android.ui.home.ProtectLibraryWindow
import com.ferrex.android.ui.home.rememberPersonalLibraries
import com.ferrex.presentation.core.CatalogRoute
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import kotlinx.serialization.json.*

/** Account routes are one workspace; every leaf returns to its exact caller. */
@Composable
internal fun PhoneAccountWorkspace(
    state: SignedInSession,
    transport: AdminTransport,
    contentPadding: PaddingValues,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryConnection: () -> Unit,
    onRetryLibrary: () -> Unit,
    onClearSelected: () -> Unit,
    selectedLibraryId: String?,
    onOpenDiagnostics: () -> Unit,
    onOpenTvAuthorization: (() -> Unit)?,
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
    libraryBinding: LibraryIndexBinding? = null,
    libraryTransport: LibraryIndexTransport? = null,
    refreshAccess: () -> Unit = {},
) {
    val identity = remember(state.serverUrl, state.user.id, state.sessionKey) { AdminIdentity(state.serverUrl, state.user.id, state.sessionKey) }
    val scanContext = LocalContext.current.applicationContext
    val scanStore = remember(scanContext) { AdminScanFileStore(directory = { scanContext.noBackupFilesDir.toPath().resolve("ferrex/admin-scans/v1") }) }
    val model: AdminWorkspace = viewModel(key = "account:${identity.origin}:${identity.userId}:${identity.sessionKey}", factory = viewModelFactory { initializer { AdminWorkspace(createSavedStateHandle(), transport, identity, scanStore) } })
    val server = rememberServerWatch(state, transport)
    val story = if (model.route == "settings") rememberStoryPreference(transport, identity, state.online) else null
    val libraryPage = model.route == "libraries" || model.route == "library:new"
    val personal = if (libraryPage && state.online && transport.isCurrent(identity)) {
        rememberPersonalLibraries(libraryBinding, libraryTransport) { created ->
            if (created != null && model.route == "library:new") {
                model.forget()
                model.back()
            }
            refreshAccess()
        }
    } else null
    val screen = personal?.screen
    val privateDraft = remember(personal, model.route) { PersonalLibraryDraft() }
    val creating = model.route == "library:new" && privateDraft.selected
    val canManage = !model.error && model.managesLibraries
    val managing = model.route == "libraries" && canManage &&
        screen?.selected?.let { it in screen.managed } == true
    val libraryBusy = (creating || managing) && screen?.busy == true
    if (creating || managing || model.route == "libraries" && !screen?.managed.isNullOrEmpty()) ProtectLibraryWindow()
    fun back() {
        if (libraryBusy) return
        if (managing) {
            if (screen.visit.route is CatalogRoute.Sharing) personal.send(screen.visit, CatalogCommand.Back)
            else personal.browser.deselect()
        } else {
            if (creating) personal?.browser?.deselect()
            model.back()
        }
    }
    BackHandler(enabled = model.route != "account") { back() }
    var confirm by remember(identity) { mutableStateOf<AccountConfirmation?>(null) }
    val ask: (String, String, () -> Unit) -> Unit = { title, body, action -> confirm = AccountConfirmation(title, body, action) }
    val askDevice: (String, AdminDeviceAction) -> Unit = { id, action ->
        model.deviceRemoval(id, action)?.let { removal ->
            val title = when (action) {
                AdminDeviceAction.Remove -> "Remove device?"
                AdminDeviceAction.Revoke -> "Revoke access?"
                AdminDeviceAction.ForgetTrust -> "Forget trusted device?"
            }
            confirm = AccountConfirmation(title,
                accountDeviceRemovalBody(removal), { model.confirmDeviceRemoval(removal) }, removal)
        }
    }
    val context = LocalContext.current
    var currentPassword by remember(identity, model.route) { mutableStateOf("") }
    var newPassword by remember(identity, model.route) { mutableStateOf("") }
    var repeatPassword by remember(identity, model.route) { mutableStateOf("") }
    // The mobile host resizes for the IME, and the caller consumes shell insets.
    // Padding for the IME here would subtract the keyboard a second time.
    BoxWithConstraints(Modifier.fillMaxSize().padding(contentPadding).consumeWindowInsets(contentPadding)) {
        val policy = FerrexLayoutPolicy(maxWidth, maxHeight, LocalDensity.current.fontScale)
        val expanded = policy.width >= (760 * LocalDensity.current.fontScale.coerceAtMost(1.4f)).dp && !policy.shortHeight
        Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(24.dp)) {
            if (expanded) {
                Column(Modifier.width(240.dp).padding(start = 24.dp, top = 20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Account", style = MaterialTheme.typography.headlineSmall, color = MaterialTheme.colorScheme.primary)
                    Text(model.profileDisplayName ?: state.user.displayName ?: state.user.username, style = MaterialTheme.typography.titleMedium)
                    Text(state.serverUrl, style = MaterialTheme.typography.bodySmall)
                    HorizontalDivider()
                    TextButton(enabled = !model.busy && !libraryBusy, onClick = model::overview) { Text("Overview") }
                    if (model.seesServer) TextButton(enabled = !model.busy && !libraryBusy,
                        onClick = { if (model.route != "server") model.open("server") }) {
                        Text("Server")
                        ServerSign(server.calls, Modifier.padding(start = 8.dp))
                    }
                    Text("Changes stay with this account.", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Box(Modifier.weight(1f).fillMaxHeight()) {
                AccountRouteState(identity, model.route) {
                    val routeScroll = rememberLazyListState()
                    val scroll = if (managing) {
                        remember(personal, screen.visit.route) { androidx.compose.foundation.lazy.LazyListState() }
                    } else routeScroll
                    val pageTitle = when {
                        managing && screen.visit.route is CatalogRoute.Sharing -> "Manage access"
                        managing -> "Library settings"
                        model.route == "account" -> model.profileDisplayName ?: state.user.displayName ?: state.user.username
                        model.route.startsWith("user:") && model.readOnly != null -> "Account"
                        else -> accountTitle(model.route)
                    }
                    // Drafts remain model-owned; native values and selection
                    // stay with the route. Resume focus through recreation only
                    // while that route remains current.
                    val route = model.route
                    val routeIsCurrent = remember(model, route) { { model.route == route } }
                    val editorFocus = rememberAccountEditorFocusState(routeIsCurrent)
                    val configuration = LocalConfiguration.current
                    val reflow = Triple(configuration.screenWidthDp, configuration.screenHeightDp, LocalDensity.current.fontScale)
                    val focusGeneration = remember(reflow) { editorFocus.beginRestoration() }
                    val inputValues = rememberSaveable(identity.origin, identity.userId, identity.sessionKey, saver = AccountInputValuesSaver) { mutableStateMapOf<String, TextFieldValue>() }
                    val inputFocus = AccountInputFocus(editorFocus, focusGeneration, inputValues, reflow)
                    // Lazy item state is omitted from recreation when its row
                    // leaves composition. Keep these nonsecret drafts with the
                    // authenticated target route, even while its catalogue loads.
                    val permissionRows = rememberAccountPermissionRows()
                    val feedbackActions = buildList {
                        if (model.mustSignIn) add(FerrexStatusAction("Sign in with password", onClick = onSignOut))
                        model.createMatch?.let { id ->
                            val library = route.startsWith("library:")
                            add(FerrexStatusAction(if (library) "Open saved library" else "Open saved account") {
                                model.open(if (library) "library:$id" else "user:$id")
                            })
                            if (model.targetId == "new") add(FerrexStatusAction("Create another") { model.startAnother() })
                        }
                    }
                    RereadAfterOutage { if (model.refreshFailed) model.refresh() }
                    if (model.notice != null || feedbackActions.isNotEmpty()) {
                        FerrexFeedback(model.notice ?: if (model.mustSignIn) "Sign in again" else "Saved",
                            kind = when {
                                model.refreshFailed -> FeedbackKind.WarningToast
                                model.error -> FeedbackKind.Alert
                                else -> FeedbackKind.Toast
                            },
                            subject = model.createMatch, actions = feedbackActions)
                    }
                    if ((managing || creating) && screen != null) {
                        CatalogFeedback(screen)
                    }
                    val rights = model.permissions
                    val serverPage = model.route == "server" && model.seesServer
                    if (libraryBusy || model.busy && !serverPage) FerrexFeedback("Checking with the server…", kind = FeedbackKind.Progress)
                    if (route.startsWith("scans:") && model.scanPreview == null) {
                        val observation = model.scanObservation
                        if (observation?.checked == true && observation.active == null) {
                            FerrexFeedback("Current active scans could not be verified.",
                                "A separate scan is unavailable until that check succeeds.", FeedbackKind.WarningToast)
                        }
                        // A progress read can be newer than history. Skip only exact duplicates.
                        model.scanProgress?.takeUnless { latest ->
                            model.scans.any { scan ->
                                scan.library_id == model.targetId &&
                                    latest == "${scan.status.replaceFirstChar { it.uppercase() }} · ${scanCounts(scan)}."
                            }
                        }?.let { FerrexFeedback("Progress update", it, FeedbackKind.Toast) }
                    }
                    val serverClock = if (serverPage) rememberServerClock(server) else null
                    val openConsole = rememberConsoleOpener(server)
                    val roomy = (if (expanded) policy.width - 264.dp else policy.width) >= (340 * policy.fontScale).dp
                    CompositionLocalProvider(LocalAccountInputFocus provides inputFocus) {
                    ServerFrame(server.takeIf { serverPage }) {
                    PhonePageColumn(state = scroll, modifier = Modifier.widthIn(max = 800.dp).fillMaxSize(), listModifier = Modifier.testTag("account.${model.route.substringBefore(':')}"), contentPadding = PaddingValues(horizontal = 20.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                        item("account:header") {
                            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                    if (model.route != "account") TextButton(onClick = ::back, enabled = !libraryBusy, modifier = Modifier.testTag("account.back")) { Text("Back") }
                                    Text(pageTitle, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f).padding(8.dp))
                                    TextButton(onClick = {
                                        model.refresh()
                                        if (serverPage) server.refresh()
                                        if (personal != null && screen != null) personal.send(screen.visit, CatalogCommand.Refresh)
                                    }, enabled = !model.busy && !libraryBusy, modifier = Modifier.testTag("account.refresh")) { Text("Refresh") }
                                }
                            }
                        }
                        when {
                            model.route == "account" -> {
                                item { Text(state.serverUrl, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                                item { AccountLink("Profile", "Display name and password") { model.open("profile") } }
                                item { AccountLink("Devices", "Manage registered devices and access") { model.open("devices") } }
                                item { AccountLink("Sessions", "Review active sign-ins") { model.open("sessions:${state.user.id}") } }
                                if (onOpenTvAuthorization != null) item { AccountLink("Sign in to a TV", "Approve a TV on this account", onOpenTvAuthorization) }
                                item { AccountLink("App & connection", "Display, connection and downloaded library data") { model.open("settings") } }
                                val seesUsers = model.allowed("users:read")
                                val seesRoles = model.allowed("users:manage_roles")
                                val seesSecurity = model.allowed("server:read_settings")
                                if (seesUsers || seesRoles || model.seesServer) {
                                    item { SectionLabel("Administration") }
                                    if (model.seesServer) item("account:server") {
                                        AccountLink("Server", if (server.calls > 0) needsYou(server.calls) else rights?.serverPage().orEmpty(),
                                            sign = { ServerSign(server.calls, said = false) }) { model.open("server") }
                                    }
                                    if (seesUsers) item { AccountLink("Users", "Accounts, roles and library access") { model.open("users") } }
                                    if (seesRoles) item { AccountLink("Roles & permissions", "Review the permissions in each role") { model.open("roles") } }
                                    if (seesSecurity) item { AccountLink("Security", "Passwords, PINs and device trust") { model.open("security") } }
                                }
                                if (model.managesLibraries) item { AccountLink("Libraries & scans", "Manage folders and scanning") { model.open("libraries") } }
                                item("account:metadata-credits") { com.ferrex.android.ui.components.MetadataCredits() }
                                item { OutlinedButton(onClick = { ask("Sign out all sessions?", "This account will be signed out on all devices.") { model.signOutAll(onSignOut) } }, modifier = Modifier.fillMaxWidth()) { Text("Sign out all sessions") } }
                            }
                            model.route == "server" -> if (serverClock != null && rights != null)
                                serverItems(server, serverClock, rights, roomy, openConsole)
                            model.route == "profile" -> item {
                                val d = model.draft()
                                FormColumn {
                                    Text("${state.user.username}", style = MaterialTheme.typography.titleMedium)
                                    if (state.requiresPinSetup) Text("Password sign-in is active. PIN sign-in is not set up for this device.", color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    Field("Display name", d.text("display_name"), { model.edit("display_name", it) }, enabled = !model.busy)
                                    SectionLabel("Change password")
                                    Text("Leave these fields empty to keep your current password. A password change signs out your sessions.")
                                    Field("Current password", currentPassword, { currentPassword = it }, secret = true, enabled = !model.busy)
                                    Field("New password", newPassword, { newPassword = it }, secret = true, enabled = !model.busy)
                                    Field("Confirm new password", repeatPassword, { repeatPassword = it }, secret = true, enabled = !model.busy)
                                }
                            }
                            model.route == "settings" -> {
                                item { SubtitlePreferenceControls(transport, identity) }
                                if (story != null) item("account:story") { StoryPreferenceControls(story) }
                                item { MobileDataControls() }
                                item { SectionLabel("On this device"); Text("Ferrex ${BuildConfig.VERSION_NAME}"); Text("Text size follows Android display settings.") }
                                item { AccountLink("Display settings", "Adjust text and display size") { runCatching { context.startActivity(Intent(Settings.ACTION_DISPLAY_SETTINGS)) } } }
                                item {
                                    SectionLabel("Connection")
                                    Text(state.serverUrl)
                                    Text(if (connectionStatus.visible) connectionStatus.message else "Connected", color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                                item { AccountLink("Retry connection", "Check the server now", onRetryConnection) }
                                item { AccountLink("Change server", "Choose another Ferrex server") { ask("Change server?", "You will leave this account and choose a server.", onChangeServer) } }
                                item { AccountLink("Reset connection", "Remove this saved connection") { ask("Reset connection?", "You will need to enter the server address and sign in again.", onResetConnection) } }
                                item {
                                    SectionLabel("Library data")
                                    Text(accountLibraryStatus(freshness), color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    if (freshness == LibraryFreshness.Syncing || (freshness is LibraryFreshness.SeriesCacheIncomplete && freshness.syncInProgress)) LinearProgressIndicator(Modifier.fillMaxWidth())
                                }
                                item { AccountLink("Refresh library", "Download current library information", onRetryLibrary) }
                                if (selectedLibraryId != null) item { AccountLink("Clear downloaded library data", "Remove this library’s downloaded information from this device") { ask("Clear downloaded library data?", "Saved collections and server media stay on the server. Use Refresh library to download the information again.", onClearSelected) } }
                                item { AccountLink("Diagnostics", "Connection and playback information", onOpenDiagnostics) }
                            }
                            model.route == "users" -> {
                                item {
                                    var query by rememberSaveable { mutableStateOf("") }
                                    Field("Find a user", query, { query = it; model.putDraft("user-search", AdminDraft(mapOf("query" to it))) })
                                    if (model.allowed("users:create")) Button(onClick = { model.open("user:new") }, modifier = Modifier.fillMaxWidth(), enabled = !model.busy) { Text("Create user") }
                                }
                                val query = model.draft("user-search").text("query")
                                items(model.users.filter { (it.username + " " + it.display_name).contains(query, true) }, key = { it.id }) { user ->
                                    AccountLink(user.display_name.ifBlank { user.username }, "@${user.username} · ${user.roles.joinToString().ifBlank { "No roles" }}${if (!user.is_active) " · Inactive" else ""}") { model.open("user:${user.id}") }
                                }
                                if (!model.busy && !model.error && model.users.isEmpty()) item { Text("No accounts found.") }
                            }
                            model.route.startsWith("user:") -> {
                                item("account:user-form") { UserForm(model, newPassword, { newPassword = it }, repeatPassword, { repeatPassword = it }) }
                                if (model.targetId != "new") {
                                    val decides = model.allowedHere("users:manage_roles")
                                    val own = model.targetId == state.user.id
                                    val administrator = model.target?.admin
                                    item("account:user-access") { SectionLabel("Access & sign-ins") }
                                    item("account:user-libraries") { AccountLink("Library access", if (decides) "Choose which libraries this account can use" else "Which libraries this account can use") { model.open("content:${model.targetId}") } }
                                    if (administrator == true) item("account:user-permissions") { Text("An administrator may do everything. There are no permissions to allow or deny.") }
                                    else if (decides && !own && administrator != null) item("account:user-permissions") { AccountLink("Permission overrides", "Allow or deny individual permissions") { model.open("permissions:${model.targetId}") } }
                                    item("account:user-sessions") { AccountLink("Active sessions", if (own || model.allowedHere("users:update")) "Sign out a device" else "Where this account is signed in") { model.open("sessions:${model.targetId}") } }
                                    if (model.mayDelete) item("account:user-delete") { DangerButton("Delete account", !model.busy) { ask("Delete this account?", "The account and its personal data will be removed.", model::deleteUser) } }
                                    else if (model.canAdmin && administrator == true && !own) item("account:user-delete") { Text("To delete this account, take the administrator role away from it first.") }
                                }
                            }
                            model.route == "roles" -> items(model.roles, key = { it.id }) { role ->
                                FormColumn { Text(role.name.replaceFirstChar { it.uppercase() }, style = MaterialTheme.typography.titleLarge); role.description?.let { Text(it) }; role.permissions.forEach { Text(permissionLabel(it), style = MaterialTheme.typography.bodyMedium) }; HorizontalDivider() }
                            }
                            model.route.startsWith("content:") -> {
                                val editable = !model.busy && model.mayChange
                                item {
                                    val d = model.draft()
                                    ReadOnly(model)
                                    Toggle("All libraries, including future libraries", d.flag("all_libraries"), { model.edit("all_libraries", it.toString()) }, editable)
                                    if (!d.flag("all_libraries")) Text("Only selected libraries are available to this account. An empty selection allows no libraries.")
                                }
                                if (!model.draft().flag("all_libraries")) items(model.libraries, key = { it.id }) { library -> Toggle(library.name, library.id in model.draft().selected, { model.select(library.id) }, editable) }
                                val missing = model.draft().selected - model.libraries.map { it.id }.toSet()
                                if (missing.isNotEmpty() && model.mayChange) item { Text("${missing.size} previously selected libraries are unavailable. They stay selected until you remove them."); TextButton(onClick = { missing.forEach { model.select(it) } }) { Text("Remove unavailable selections") } }
                                if (model.conflict) item {
                                    Text("The server now allows ${if (model.content?.all_libraries == true) "all libraries" else model.libraries.filter { it.id in model.content?.library_ids.orEmpty() }.joinToString { it.name }.ifBlank { "no libraries" }}. Your selection is retained.")
                                    TextButton(onClick = { model.acceptContentRevision(true) }) { Text("Keep my selection with latest version") }
                                    TextButton(onClick = { model.acceptContentRevision(false) }) { Text("Use saved access") }
                                }
                            }
                            model.route.startsWith("permissions:") -> {
                                item { Text("Overrides take precedence over roles. Review the effective permission after each change.") }
                                items(model.permissionCatalogue, key = { it.name }) { permission ->
                                    val draft = permissionRows[permission.name]
                                    FormColumn {
                                        AccountLink(permissionLabel(permission.name), if (model.targetPermissions?.has(permission.name) == true) "Allowed" else "Denied") { permissionRows.toggle(permission.name) }
                                        if (draft.expanded) {
                                            permission.description?.let { Text(it) }
                                            if (model.mayChange) Field("Reason (optional)", draft.reason, { permissionRows.editReason(permission.name, it) }, id = "permission:${permission.name}:reason")
                                            if (model.mayChange) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                                // Nobody gives a permission that they do not have.
                                                if (model.allowed(permission.name)) OutlinedButton(onClick = { ask("Allow ${permissionLabel(permission.name)}?", overrideExplanation(permission.name, true)) { model.overridePermission(permission.name, true, permissionRows[permission.name].reason) } }, enabled = !model.busy) { Text("Allow") }
                                                OutlinedButton(onClick = { ask("Deny ${permissionLabel(permission.name)}?", overrideExplanation(permission.name, false)) { model.overridePermission(permission.name, false, permissionRows[permission.name].reason) } }, enabled = !model.busy) { Text("Deny") }
                                            }
                                            HorizontalDivider()
                                        }
                                    }
                                }
                            }
                            model.route.startsWith("sessions:") -> {
                                item { Text(if (model.mayChange) "Active sign-ins for this account. Signing out the current session returns it to sign-in." else "Active sign-ins for this account.") }
                                if (!model.busy && !model.error && model.sessions.isEmpty()) item { Text("No active sessions.") }
                                items(model.sessions, key = { it.id }) { session -> FormColumn {
                                    Text(session.device_name ?: "Unnamed device", style = MaterialTheme.typography.titleMedium)
                                    Text("Last active ${accountDateTime(java.util.Date(if (session.last_active < 100_000_000_000L) session.last_active * 1000 else session.last_active))}")
                                    session.ip_address?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                                    if (model.mayChange) OutlinedButton(onClick = { ask("Sign out this session?", "This device will need to sign in again.") { model.revokeSession(session.id) } }, enabled = !model.busy) { Text("Sign out session") }
                                    HorizontalDivider()
                                } }
                            }
                            model.route == "devices" -> {
                                if (!model.mustSignIn && !model.busy && !model.error && model.deviceRows.isEmpty()) item { Text("No registered devices.") }
                                items(model.deviceRows, key = { it.device.id }) { row -> FormColumn {
                                    val device = row.device
                                    val presentation = accountDevicePresentation(row)
                                    Text(presentation.title, style = MaterialTheme.typography.titleMedium)
                                    var deviceName by remember(device.id,device.name) { mutableStateOf(device.name) }
                                    OutlinedTextField(deviceName,{deviceName=it.take(128)},label={Text("Device name")},singleLine=true,enabled=!model.busy,modifier=Modifier.fillMaxWidth())
                                    TextButton(enabled=!model.busy && deviceName.isNotBlank() && deviceName!=device.name,onClick={model.renameDevice(device.id,deviceName)}) {Text("Save name")}
                                    if (presentation.isCurrent) Text("This device", style = MaterialTheme.typography.labelLarge,
                                        color = MaterialTheme.colorScheme.primary)
                                    Text(presentation.detail, style = MaterialTheme.typography.bodyMedium)
                                    Text(presentation.activity?.let { "${presentation.activityLabel} ${accountDateTime(java.util.Date.from(it))}" }
                                        ?: presentation.activityLabel, style = MaterialTheme.typography.bodySmall)
                                    Text(device.status.replaceFirstChar { it.uppercase() } + if (device.pin_configured) " · PIN set" else "")
                                    if (!device.status.equals("revoked", true)) {
                                        OutlinedButton(enabled = !model.busy, onClick = { askDevice(device.id, AdminDeviceAction.Revoke) }) { Text("Revoke access") }
                                        if (row.remembered) TextButton(enabled = !model.busy, onClick = { askDevice(device.id, AdminDeviceAction.ForgetTrust) }) { Text("Forget trust") }
                                    }
                                    DangerButton("Remove device", !model.busy) { askDevice(device.id, AdminDeviceAction.Remove) }
                                    HorizontalDivider()
                                } }
                            }
                            managing -> {
                                personalLibrarySettings(personal, model.busy)
                            }
                            model.route == "libraries" -> {
                                if (model.allowed("libraries:create")) item { Button(onClick = { model.open("library:new") }, modifier = Modifier.fillMaxWidth(), enabled = !model.busy) { Text("Add library") } }
                                val owned = if (canManage && !model.busy) screen?.managed.orEmpty().filter { row ->
                                    model.libraries.none { it.id == row.id }
                                } else emptyList()
                                if (!model.busy && !model.error && model.libraries.isEmpty() && owned.isEmpty()) item { Text("No libraries yet. Add one to choose folders and start scanning.") }
                                items(model.libraries, key = { it.id }) { library -> AccountLink(library.name, "${library.library_type} · ${if (library.enabled) "Enabled" else "Disabled"}") { model.open("library:${library.id}") } }
                                items(owned, key = { it.id }) { library ->
                                    AccountLink(library.name, LibraryTypeChoice.PersonalVideos.label) {
                                        if (!model.busy && !model.error) personal?.browser?.manage(library)
                                    }
                                }
                            }
                            model.route.startsWith("library:") -> {
                                item { LibraryForm(model, personal, privateDraft) }
                                if (model.targetId != "new") {
                                    if (model.allowed("libraries:scan")) item { AccountLink("Scans", "Start, pause or review a scan") { model.open("scans:${model.targetId}") } }
                                    if (model.allowed("libraries:delete")) item { DangerButton("Remove library", !model.busy) { ask("Remove this library?", "The library and its indexed information will be removed. Files in its folders are not deleted.", model::deleteLibrary) } }
                                }
                            }
                            model.route.startsWith("folders:") -> {
                                item { Text(model.browser?.display_path.orEmpty(), style = MaterialTheme.typography.titleMedium); Button(onClick = model::chooseFolder, enabled = model.browser != null && !model.busy) { Text("Use this folder") } }
                                model.browser?.parent_path?.let { parent -> item { TextButton(onClick = { model.open("folders:$parent") }) { Text("Parent folder") } } }
                                items(model.browser?.entries.orEmpty().filter { it.kind.equals("directory", true) && it.name != ".." }, key = { it.relative_path }) { entry -> AccountLink(entry.name, "Folder") { model.open("folders:${entry.relative_path}") } }
                            }
                            model.route.startsWith("scans:") -> {
                                val target = model.scanTarget()
                                val observation = model.scanObservation
                                val scans = model.scans.filter { it.library_id == model.targetId }
                                item {
                                    Text(model.libraries.firstOrNull { it.id == model.targetId }?.name ?: "Library scan", style = MaterialTheme.typography.titleLarge)
                                    val sent = observation?.receipt?.dispatched == true
                                    ScanReceiptSummary(observation, busy = model.busy)
                                    Button(onClick = { target?.let { if (sent) model.checkScan(it) else model.startScan(it) } },
                                        enabled = target != null && !model.busy && model.scanPreview == null && model.allowed("libraries:scan"), modifier = Modifier.fillMaxWidth()) {
                                        Text(if (model.busy) "Please wait…" else if (sent) "Check scan request" else "Start scan")
                                    }
                                    if (!sent) TextButton(onClick = { target?.let { model.checkScan(it) } }, enabled = target != null && !model.busy && model.scanPreview == null) { Text("Check scan request") }
                                    if (sent) TextButton(onClick = { target?.let { model.prepareScan(it) } }, enabled = target != null && !model.busy && model.scanPreview == null && observation?.consent != null) { Text("Prepare a separate scan") }
                                    observation?.let { ScanReceiptDetails(it) }
                                }
                                items(observation?.receipt?.previous.orEmpty(), key = { "scan:previous:${it.commandId}" }) { previous ->
                                    val checked = observation?.previous?.get(previous.commandId)
                                    val status = checked?.status ?: previous.terminal?.let { "last observed ${it.status}" } ?: "outcome unresolved"
                                    Text("Previous request · $status", style = MaterialTheme.typography.bodySmall)
                                    TextButton(onClick = { target?.let { model.checkScan(it, previous.commandId) } }, enabled = target != null && !model.busy && model.scanPreview == null) { Text("Check original request") }
                                    ScanRequestDetails(previous.commandId,
                                        checked?.scanId ?: previous.terminal?.scanId ?: previous.acceptedId,
                                        checked?.canonical ?: previous.terminal?.canonical ?: previous.canonical,
                                        label = "Original request details")
                                }

                                if (scans.isEmpty() && !model.busy && !model.error) item { Text("No scans to show.") }
                                if (scans.isNotEmpty()) item("scan:history") { SectionLabel("Scan status") }
                                items(scans, key = { it.scan_id }) { scan -> FormColumn {
                                    Text(scan.status.replaceFirstChar { it.uppercase() }, style = MaterialTheme.typography.titleMedium)
                                    Text(scanCounts(scan))
                                    if (scan.started_at.isNotBlank()) Text(scanStartedAt(scan.started_at), style = MaterialTheme.typography.bodySmall)
                                    if (scan.status in setOf("running", "pending")) OutlinedButton(enabled = !model.busy, onClick = { model.scanCommand(scan, "pause") }) { Text("Pause") }
                                    if (scan.status == "paused") OutlinedButton(enabled = !model.busy, onClick = { model.scanCommand(scan, "resume") }) { Text("Resume") }
                                    if (scan.status in setOf("running", "pending", "paused")) TextButton(enabled = !model.busy, onClick = { ask("Cancel scan?", "Completed indexing is retained.") { model.scanCommand(scan, "cancel") } }) { Text("Cancel scan") }
                                    TextButton(onClick = { model.scanDetails(scan) }, enabled = !model.busy) { Text("Refresh progress") }; HorizontalDivider()
                                } }
                            }
                            model.route == "security" -> item { SecurityForm(model) }

                        }
                        val page = model.route
                        if (model.mayChange && (page == "profile" || page.startsWith("user:") || page.startsWith("library:") || page.startsWith("content:") || page == "security")) item("account:save") {
                            Surface(tonalElevation = 2.dp) {
                                Box(Modifier.fillMaxWidth().padding(vertical = 10.dp)) {
                                    when {
                                        page == "profile" -> SaveButton("Save profile", !model.busy && model.drafts.containsKey(page) && (newPassword.isEmpty() || (newPassword == repeatPassword && currentPassword.isNotEmpty()))) {
                                            model.saveProfile(currentPassword, newPassword); currentPassword = ""; newPassword = ""; repeatPassword = ""
                                        }
                                        page.startsWith("user:") -> {
                                            val creating = model.targetId == "new"
                                            if (!creating && !model.allowed("users:update")) SaveButton("Save roles", !model.busy, model::saveRoles)
                                            else SaveButton(if (creating) "Create account" else "Save account", !model.busy && (!creating || model.createMatch == null) && model.drafts.containsKey(page) && newPassword == repeatPassword && (!creating || newPassword.isNotEmpty())) {
                                                model.saveUser(newPassword); newPassword = ""; repeatPassword = ""
                                            }
                                        }
                                        page.startsWith("library:") -> {
                                            val adding = model.targetId == "new"
                                            val ready = !creating || (!model.error && screen != null &&
                                                privateDraft.choice in LibraryTypeChoice.offered(screen) &&
                                                screen.preset == privateDraft.choice?.preset &&
                                                screen.visit.route == CatalogRoute.Create && privateDraft.name.isNotBlank() &&
                                                privateDraft.folders.isNotEmpty())
                                            SaveButton(if (adding) "Add library" else "Save library",
                                                ready && !model.busy && !libraryBusy && (!adding || model.createMatch == null)) {
                                                if (!creating) model.saveLibrary()
                                                else if (personal != null && screen != null && model.route == "library:new") {
                                                    personal.send(screen.visit, CatalogCommand.Create(
                                                        privateDraft.name.trim(), privateDraft.folders.toList()))
                                                }
                                            }
                                        }
                                        page.startsWith("content:") -> SaveButton("Save library access", !model.busy && !model.conflict && model.content != null, model::saveContent)
                                        page == "security" -> SaveButton("Save security settings", !model.busy && model.security != null, model::saveSecurity)
                                    }
                                }
                            }
                        }
                        item("account:bottom-space") { Spacer(Modifier.height(24.dp)) }
                    }
                    }
                    }
                }
            }
        }
    }
    model.scanPreview?.let { preview ->
        AlertDialog(
            onDismissRequest = { model.cancelScanPreview(preview.id) },
            title = { Text(if (preview.reading) "Checking original request" else "Start a separate scan?") },
            text = { Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(model.libraries.firstOrNull { it.id == preview.target.library }?.name ?: "Library scan")
                if (preview.reading) Text("Reading the original and current active scan state. Nothing has been cleared.")
                else if (preview.observation?.consent == AdminScanConsent.KeepUnresolved) {
                    Text("The original request remains unresolved. This sends a different request and may perform additional work. The original stays available for checking.")
                    preview.observation?.let { ScanReceiptDetails(it) }
                } else {
                    preview.observation?.let { ScanReceiptSummary(it) }
                    Text("This sends one different request. The original request and its observed outcome are retained.")
                    preview.observation?.let { ScanReceiptDetails(it) }
                }
            } },
            confirmButton = { if (!preview.reading) TextButton(onClick = { model.confirmScanPreview(preview) }, enabled = !model.busy && model.allowed("libraries:scan")) { Text("Start separate scan") } },
            dismissButton = { TextButton(onClick = { model.cancelScanPreview(preview.id) }) { Text("Cancel") } },
        )
    }
    confirm?.let { confirmation ->
        if (confirmation.deviceRemoval?.let(model::acceptsDeviceRemoval) != false) {
            AlertDialog(
                onDismissRequest = { confirm = null },
                title = { Text(confirmation.title) },
                text = {
                    // AlertDialog measures the remaining text height after its
                    // title and actions. Scroll that slot at the user's full
                    // font size, and start each new confirmation at its target.
                    key(confirmation) {
                        Text(confirmation.body, Modifier.verticalScroll(rememberScrollState()))
                    }
                },
                confirmButton = { TextButton(onClick = { confirm = null; confirmation.action() }) {
                    Text(if (confirmation.deviceRemoval?.action == AdminDeviceAction.Remove) "Remove device" else "Confirm")
                } },
                dismissButton = { TextButton(onClick = { confirm = null }) { Text("Cancel") } },
            )
        } else SideEffect { confirm = null }
    }
}

@Composable
private fun ScanReceiptSummary(observation: AdminScanObservation?, busy: Boolean = false) {
    val run = observation?.run
    val summary = when {
        observation == null -> "Starting a scan schedules work. Refresh to follow progress."
        run != null -> (if (observation.savedTerminal) "Last observed " else "") + run.status.replaceFirstChar { it.uppercase() }
        busy -> "Waiting for scan request confirmation…"
        observation.receipt?.dispatched == true -> "Original outcome unresolved. Its request is retained."
        else -> "This request has not been sent."
    }
    val height = with(LocalDensity.current) { 52.sp.toDp() }
    key(summary) { Text(summary, Modifier.fillMaxWidth().height(height).verticalScroll(rememberScrollState())) }
}

@Composable
private fun ScanReceiptDetails(observation: AdminScanObservation) {
    observation.receipt?.let { receipt ->
        ScanRequestDetails(receipt.commandId, observation.run?.scanId ?: receipt.acceptedId,
            observation.run?.canonical ?: receipt.canonical)
    }
}

@Composable
private fun ScanRequestDetails(commandId: String, scanId: String?, canonical: String?, label: String = "Request details") {
    var expanded by rememberSaveable(commandId) { mutableStateOf(false) }
    TextButton(onClick = { expanded = !expanded }, modifier = Modifier.testTag("scan.request-details.$commandId")) {
        Text(if (expanded) "Hide ${label.lowercase()}" else label)
    }
    if (expanded) SelectionContainer {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("Request $commandId", style = MaterialTheme.typography.bodySmall)
            scanId?.let { Text("Scan $it", style = MaterialTheme.typography.bodySmall) }
            canonical?.let { Text("Run correlation $it", style = MaterialTheme.typography.bodySmall) }
        }
    }
}

private data class AccountConfirmation(val title: String, val body: String, val action: () -> Unit,
    val deviceRemoval: AdminDeviceRemoval? = null)
private fun accountDateTime(date: java.util.Date): String = java.text.DateFormat.getDateTimeInstance(
    java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT).format(date)
private fun scanStartedAt(iso: String): String = runCatching {
    "Started ${accountDateTime(java.util.Date.from(java.time.Instant.parse(iso)))}"
}.getOrDefault("Start time unavailable")
private fun scanCounts(scan: AdminScan): String =
    "${scan.completed_items} of ${scan.total_items} items · ${scan.failed_items} failed · ${scan.needs_attention_items} need attention"
private fun accountLibraryStatus(freshness: LibraryFreshness): String = when (freshness) {
    LibraryFreshness.Empty -> "No library information downloaded for this selection."
    LibraryFreshness.Syncing -> "Downloading library information…"
    is LibraryFreshness.Fresh -> "${freshness.itemCount} titles downloaded."
    is LibraryFreshness.StaleOffline -> "Offline — downloaded library information remains available. Refresh after reconnecting."
    is LibraryFreshness.SeriesCacheIncomplete -> "${freshness.completedBundles} of ${freshness.expectedBundles} series downloaded. " + when {
        freshness.syncInProgress -> "Download in progress…"
        freshness.paused -> "Download paused. Refresh to continue."
        else -> "Refresh to finish downloading."
    }
    is LibraryFreshness.CorruptRebuilding -> "Downloaded library information needs repair. Refresh to try again."
    is LibraryFreshness.ErrorRetryable -> "Library information could not be refreshed. Try again or open Diagnostics."
}
private fun accountTitle(route: String) = when (route.substringBefore(':')) { "account" -> "Account"; "server" -> "Server"; "profile" -> "Profile"; "settings" -> "App & connection"; "users" -> "Users"; "user" -> if (route.endsWith(":new")) "Create user" else "Edit account"; "content" -> "Library access"; "permissions" -> "Permission overrides"; "roles" -> "Roles & permissions"; "devices" -> "Devices"; "sessions" -> "Sessions"; "libraries" -> "Libraries & scans"; "library" -> if (route.endsWith(":new")) "Add library" else "Library settings"; "folders" -> "Choose folder"; "scans" -> "Scans"; "security" -> "Security"; else -> "Account" }
private fun overrideExplanation(name: String, allow: Boolean) = when {
    name != "users:share_with" -> "This overrides the account's role settings."
    allow -> "This account can see other active users’ names and choose who can access its collections and channels."
    else -> "This hides the people picker. Existing selections stay in effect until the owner changes visibility."
}

private fun permissionLabel(name: String) = if (name == "users:share_with") "Share with specific users"
    else name.replace(':', ' ').replace('_', ' ').replaceFirstChar { it.uppercase() }

@Composable private fun FormColumn(content: @Composable ColumnScope.() -> Unit) { Column(verticalArrangement = Arrangement.spacedBy(12.dp), content = content) }
@Composable private fun SectionLabel(text: String) { Text(text, style = MaterialTheme.typography.titleLarge, color = MaterialTheme.colorScheme.primary, modifier = Modifier.padding(top = 10.dp)) }
@Composable private fun AccountLink(title: String, subtitle: String, action: () -> Unit) = AccountLink(title, subtitle, {}, action)
@Composable private fun AccountLink(title: String, subtitle: String, sign: @Composable () -> Unit, action: () -> Unit) {
    Column(Modifier.fillMaxWidth().clickable(onClick = action).heightIn(min = 64.dp).padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(title, style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary); sign()
        }
        Text(subtitle, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .35f))
}
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable private fun Field(label: String, value: String, onChange: (String) -> Unit, secret: Boolean = false, multiline: Boolean = false, enabled: Boolean = true, numeric: Boolean = false, id: String = label, transient: Boolean = false) {
    val inputFocus = LocalAccountInputFocus.current
    var localInput by remember(id, transient) { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    val input = if (secret || transient) localInput else inputFocus.values[id] ?: TextFieldValue(value, TextRange(value.length))
    LaunchedEffect(value) {
        if (value != input.text) {
            val updated = TextFieldValue(value, TextRange(input.selection.start.coerceAtMost(value.length), input.selection.end.coerceAtMost(value.length)))
            if (secret || transient) localInput = updated else inputFocus.values[id] = updated
        }
    }
    // Keep the controlled value/selection above the native widget lifetime.
    // A new geometry retires its old focus/selection relocation work, rather
    // than letting it finish against the replacement layout's coordinates.
    // Text edits and deliberate scrolling never change this key.
    key(inputFocus.reflow) {
        val bringIntoView = remember { BringIntoViewRequester() }
        val requester = remember { FocusRequester() }
        var focused by remember { mutableStateOf(false) }
        val imeBottom = WindowInsets.ime.getBottom(LocalDensity.current)
        LaunchedEffect(inputFocus.editor.restoreField, inputFocus.generation, enabled) {
            if (enabled && inputFocus.editor.shouldRestore(inputFocus.generation, id)) {
                withFrameNanos { }
                if (inputFocus.editor.shouldRestore(inputFocus.generation, id)) requester.requestFocus()
            }
        }
        LaunchedEffect(focused, imeBottom) {
            withFrameNanos { }
            if (focused && inputFocus.editor.ownsFocus(inputFocus.generation, id)) bringIntoView.bringIntoView()
        }
        OutlinedTextField(input, { next ->
            if (secret || transient) localInput = next else inputFocus.values[id] = next
            if (next.text != value) onChange(next.text)
        }, label = { Text(label) }, modifier = Modifier.fillMaxWidth().bringIntoViewRequester(bringIntoView).focusRequester(requester)
            .onFocusChanged {
                if (inputFocus.editor.focusChanged(inputFocus.generation, id, it.isFocused)) focused = it.isFocused
            }.testTag("account.field.$label"), enabled = enabled, singleLine = !multiline, minLines = if (multiline) 3 else 1, visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(keyboardType = when {
                secret -> androidx.compose.ui.text.input.KeyboardType.Password
                numeric -> androidx.compose.ui.text.input.KeyboardType.Number
                else -> androidx.compose.ui.text.input.KeyboardType.Text
            }))
    }
}
private class AccountInputFocus(val editor: AccountEditorFocusState, val generation: Long, val values: SnapshotStateMap<String, TextFieldValue>, val reflow: Triple<Int, Int, Float>)
private val LocalAccountInputFocus = staticCompositionLocalOf<AccountInputFocus> { error("Account field outside its route") }
// Secret fields deliberately use remember only and never enter this saver.
private val AccountInputValuesSaver = mapSaver<SnapshotStateMap<String, TextFieldValue>>(
    save = { values -> values.mapValues { (_, value) -> with(TextFieldValue.Saver) { save(value) } } },
    restore = { saved -> mutableStateMapOf<String, TextFieldValue>().apply { saved.forEach { (id, value) -> if (value != null) TextFieldValue.Saver.restore(value)?.let { put(id, it) } } } },
)
@Composable private fun Toggle(label: String, checked: Boolean, onChange: (Boolean) -> Unit, enabled: Boolean = true) {
    Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable(enabled = enabled) { onChange(!checked) }, verticalAlignment = Alignment.CenterVertically) { Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge); Checkbox(checked, onChange, enabled = enabled) }
}
@Composable private fun SaveButton(label: String, enabled: Boolean, onClick: () -> Unit) { Button(onClick, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("account.save")) { Text(label) } }
@Composable private fun DangerButton(label: String, enabled: Boolean, onClick: () -> Unit) { OutlinedButton(onClick, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp), colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.error)) { Text(label) } }

@Composable private fun ReadOnly(model: AdminWorkspace) {
    model.readOnly?.let { Text(it, color = MaterialTheme.colorScheme.onSurfaceVariant) }
}

@Composable private fun UserForm(model: AdminWorkspace, password: String, onPassword: (String) -> Unit, repeat: String, onRepeat: (String) -> Unit) {
    val d = model.draft(); val creating = model.targetId == "new"
    val editable = if (creating) model.mayChange else model.allowedHere("users:update")
    val setsPassword = if (creating) editable else model.canAdmin
    FormColumn {
        ReadOnly(model)
        Field("Username", d.text("username"), { model.edit("username", it) }, enabled = creating && !model.busy)
        Field("Display name", d.text("display_name"), { model.edit("display_name", it) }, enabled = !model.busy && editable)
        Field("Email (optional)", d.text("email"), { model.edit("email", it) }, enabled = !model.busy && editable)
        Field("Avatar URL (optional)", d.text("avatar_url"), { model.edit("avatar_url", it) }, enabled = !model.busy && editable)
        Toggle("Account active", d.flag("is_active"), { model.edit("is_active", it.toString()) }, !model.busy && editable && model.targetId != model.identity.userId)
        if (model.allowed("users:manage_roles")) {
            SectionLabel("Roles")
            model.roles.forEach { role ->
                val mayTurn = (creating || model.target != null) && model.permissions?.mayTurn(role, model.target) == true
                // A role that they can neither give nor take away is only shown where the account has it.
                if (mayTurn || role.id in d.selected) Toggle(role.name.replaceFirstChar { it.uppercase() }, role.id in d.selected, { model.select(role.id) }, !model.busy && mayTurn)
            }
            if (creating && d.selected.isEmpty()) Text("The standard user role is assigned when no role is selected.")
        }
        if (setsPassword) {
            SectionLabel(if (creating) "Password" else "Reset password")
            if (!creating) Text("Leave blank to keep the current password. Resetting it signs out this account's sessions.")
            Field(if (creating) "Password" else "New password", password, onPassword, secret = true, enabled = !model.busy)
            Field("Confirm password", repeat, onRepeat, secret = true, enabled = !model.busy)
        }
    }
}

@Composable
private fun LibraryForm(model: AdminWorkspace, personal: PersonalLibraries?, draft: PersonalLibraryDraft) {
    val d = model.draft()
    val creating = model.targetId == "new"
    val screen = personal?.screen
    val personalType = creating && draft.selected
    val input = LocalAccountInputFocus.current
    if (personalType && (model.error || !model.allowed("libraries:create") || draft.choice !in LibraryTypeChoice.offered(screen))) {
        Text(screen?.notice ?: "The server could not confirm access. Reopen Libraries to check the result.")
        return
    }
    val editable = !model.busy && model.mayChange && !(personalType && screen?.busy == true)
    FormColumn {
        ReadOnly(model)
        Field("Library name", if (personalType) draft.name else d.text("name"), {
            if (personalType) draft.name = it else model.edit("name", it)
        }, enabled = editable, transient = personalType)
        if (!creating) Text(d.text("library_type"))
        else if (personal != null && screen != null && !model.error && model.allowed("libraries:create") &&
            LibraryTypeChoice.offered(screen).size > 2) {
            val current = when {
                personalType -> requireNotNull(draft.choice)
                d.text("library_type") == "Series" -> LibraryTypeChoice.Series
                else -> LibraryTypeChoice.Movies
            }
            LibraryTypeField(current, editable, LibraryTypeChoice.offered(screen)) { next ->
                if (next == LibraryTypeChoice.PersonalVideos || next.preset != null) {
                    if (draft.selected) {
                        personal.browser.deselect()
                        draft.folders.clear()
                    } else {
                        draft.name = d.text("name")
                        input.values.remove("Library name")
                        if (draft.name.isNotEmpty()) model.edit("name", "")
                    }
                    draft.choice = next
                    personal.send(personal.browser.state.value.visit, CatalogCommand.Go(CatalogRoute.Create, next.preset))
                } else {
                    personal.browser.deselect()
                    draft.clear()
                    model.edit("library_type", next.name)
                }
            }
        } else {
            Toggle("TV series", d.text("library_type") == "Series", {
                model.edit("library_type", if (it) "Series" else "Movies")
            }, editable)
        }
        if (personalType && personal != null) {
            PersonalFolderFields(personal, draft)
            return@FormColumn
        }
        Field("Folders (one per line)", d.text("paths"), { model.edit("paths", it) }, multiline = true, enabled = editable)
        if (model.mayChange) TextButton(onClick = { model.open("folders:") }, enabled = editable) { Text("Browse server folders") }
        Toggle("Library enabled", d.flag("enabled"), { model.edit("enabled", it.toString()) }, editable)
        Toggle("Scan automatically", d.flag("auto_scan"), { model.edit("auto_scan", it.toString()) }, editable)
        Toggle("Watch folders for changes", d.flag("watch_for_changes"), { model.edit("watch_for_changes", it.toString()) }, editable)
        Toggle("Analyze media while scanning", d.flag("analyze_on_scan"), { model.edit("analyze_on_scan", it.toString()) }, editable)
        Field("Scan interval (minutes)", d.text("scan_interval_minutes"), { model.edit("scan_interval_minutes", it) }, enabled = editable, numeric = true)
        Field("Retry attempts", d.text("max_retry_attempts"), { model.edit("max_retry_attempts", it) }, enabled = editable, numeric = true)
        Field("Movies per scan batch", d.text("movie_ref_batch_size"), { model.edit("movie_ref_batch_size", it) }, enabled = editable, numeric = true)
    }
}

@Composable private fun SecurityForm(model: AdminWorkspace) {
    val groups = linkedMapOf("admin_password_policy" to "Administrator passwords", "user_password_policy" to "User passwords", "pin_policy" to "PIN security", "device_trust_policy" to "Remembered devices")
    val labels = mapOf("enforce" to "Enforce password rules", "min_length" to "Minimum length", "max_length" to "Maximum length", "require_uppercase" to "Require an uppercase letter", "require_lowercase" to "Require a lowercase letter", "require_number" to "Require a number", "require_special" to "Require a special character", "require_numeric" to "Numbers only", "reject_repeated_digits" to "Reject repeated digits", "max_consecutive_identical" to "Maximum identical digits in a row", "reject_sequential_digits" to "Reject sequential digits", "remember_device_default" to "Remember devices by default", "trust_duration_days" to "Trust duration (days)", "pin_max_attempts" to "PIN attempts before lockout", "pin_lockout_minutes" to "PIN lockout (minutes)", "admin_pin_unlock_enabled" to "Administrator PIN unlock")
    val editable = !model.busy && model.mayChange
    FormColumn {
        ReadOnly(model)
        groups.forEach { (group, label) ->
            val settings = model.security?.get(group) as? JsonObject
            if (settings != null) {
                SectionLabel(label)
                settings.forEach { (key, value) ->
                    val primitive = value as? JsonPrimitive
                    if (primitive != null && (primitive.booleanOrNull != null || primitive.intOrNull != null)) {
                        val field = "$group.$key"
                        if (key == "admin_pin_unlock_enabled") Text("Administrator actions always require a password.")
                        else if (primitive.booleanOrNull != null) Toggle(labels[key] ?: permissionLabel(key), model.draft().flag(field), { model.edit(field, it.toString()) }, editable && key != "require_numeric")
                        else Field(labels[key] ?: permissionLabel(key), model.draft().text(field), { model.edit(field, it) }, enabled = editable, numeric = true, id = field)
                    }
                }
            }
        }
    }
}
