package com.ferrex.android.core.admin

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import java.net.URLEncoder
import java.util.UUID

/** One account-scoped workspace. Drafts contain no passwords or transport credentials. */
class AdminWorkspace internal constructor(private val saved: SavedStateHandle, val transport: AdminTransport, val identity: AdminIdentity, scanStore: AdminScanReceiptStore) : ViewModel() {
    private val json = transport.json
    private val scanRecovery = AdminScanRecovery(transport, identity, scanStore)
    internal var scanObservation by mutableStateOf<AdminScanObservation?>(null); private set
    internal var scanPreview by mutableStateOf<AdminScanPreview?>(null); private set
    var route by mutableStateOf("account"); private set
    var profileDisplayName by mutableStateOf<String?>(null); private set
    private var stack = listOf("account")
    var busy by mutableStateOf(false); private set
    var notice by mutableStateOf<String?>(null); private set
    var error by mutableStateOf(false); private set
    var refreshFailed by mutableStateOf(false); private set
    var permissions by mutableStateOf<AdminPermissions?>(null); private set
    var users by mutableStateOf<List<AdminUser>>(emptyList()); private set
    var roles by mutableStateOf<List<AdminRole>>(emptyList()); private set
    var permissionCatalogue by mutableStateOf<List<AdminPermission>>(emptyList()); private set
    var targetPermissions by mutableStateOf<AdminPermissions?>(null); private set
    var content by mutableStateOf<AdminContentAccess?>(null); private set
    var sessions by mutableStateOf<List<AdminSession>>(emptyList()); private set
    var devices by mutableStateOf<List<AdminDevice>>(emptyList()); private set
    var trusted by mutableStateOf<List<AdminTrustedDevice>>(emptyList()); private set
    internal val deviceRows: List<AdminDeviceRow> get() {
        if (!transport.isCurrent(identity)) return emptyList()
        val rows = adminDeviceRows(identity, devices, trusted, transport.currentDeviceSessionId(identity))
        return rows.takeIf { transport.isCurrent(identity) }.orEmpty()
    }
    var libraries by mutableStateOf<List<AdminLibrary>>(emptyList()); private set
    var scans by mutableStateOf<List<AdminScan>>(emptyList()); private set
    var scanProgress by mutableStateOf<String?>(null); private set
    var browser by mutableStateOf<AdminRootBrowser?>(null); private set
    var security by mutableStateOf<JsonObject?>(null); private set
    var drafts by mutableStateOf<Map<String, AdminDraft>>(emptyMap()); private set
    var mustSignIn by mutableStateOf(false); private set
    var conflict by mutableStateOf(false); private set
    var createMatch by mutableStateOf<String?>(null); private set
    private var routeGeneration = 0L
    private var mutating = false
    private var refreshPending = false
    private class SupersededRoute : Exception()
    private var pendingLibrary = false
    private var pendingUser = false

    init {
        if (saved.get<String>("owner") == json.encodeToString(identity)) {
            drafts = saved.get<String>("drafts")?.let { runCatching { json.decodeFromString<Map<String, AdminDraft>>(it) }.getOrNull() } ?: emptyMap()
            stack = saved.get<ArrayList<String>>("routes")?.toList()?.takeIf { it.isNotEmpty() } ?: stack
            route = stack.last()
            pendingLibrary = saved["pendingLibrary"] ?: false
            pendingUser = saved["pendingUser"] ?: false
        } else {
            // A fresh login clears unrelated UI drafts but must not erase an
            // available original scan receipt for the same server/account.
            val previousOwner = saved.get<String>("owner")?.let { runCatching { json.decodeFromString<AdminIdentity>(it) }.getOrNull() }
            val scans = if (previousOwner?.origin == identity.origin && previousOwner.userId == identity.userId) {
                saved.get<String>("drafts")?.let { runCatching { json.decodeFromString<Map<String, AdminDraft>>(it) }.getOrNull() }
                    .orEmpty().filterKeys { it.startsWith("scan-intent:") }
            } else emptyMap()
            saved.keys().forEach { saved.remove<Any>(it) }
            saved["owner"] = json.encodeToString(identity)
            if (scans.isNotEmpty()) { drafts = scans; saved["drafts"] = json.encodeToString(scans) }
        }
        refresh()
    }
    fun draft(key: String = route) = drafts[key] ?: AdminDraft()
    fun edit(key: String, value: String) { putDraft(route, draft().with(key, value)) }
    fun select(id: String) { val d = draft(); putDraft(route, d.copy(selected = if (id in d.selected) d.selected - id else d.selected + id)) }
    fun putDraft(key: String, draft: AdminDraft) { drafts = drafts + (key to draft); saved["drafts"] = json.encodeToString(drafts) }
    private fun seed(key: String, value: AdminDraft) { if (key !in drafts) putDraft(key, value) }
    fun startAnother() {
        if (createMatch == null || busy) return
        forget(); createMatch = null; pendingLibrary = false; pendingUser = false
        saved["pendingLibrary"] = false; saved["pendingUser"] = false
        refresh()
    }
    fun forget(key: String = route) { drafts = drafts - key; saved["drafts"] = json.encodeToString(drafts) }
    fun open(next: String) { if (busy) return; stack = stack + next; route = next; routeGeneration++; scanPreview = null; scanObservation = null; saved["routes"] = ArrayList(stack); notice = null; scanProgress = null; conflict = false; createMatch = null; refresh() }
    fun back(): Boolean {
        if (stack.size <= 1) return false
        if (busy && mutating) return true
        stack = stack.dropLast(1); route = stack.last(); routeGeneration++; scanPreview = null; scanObservation = null
        saved["routes"] = ArrayList(stack); notice = null; scanProgress = null; conflict = false
        if (busy) refreshPending = true else refresh()
        return true
    }
    fun overview() {
        if (busy) return
        stack = listOf("account"); route = "account"; routeGeneration++; scanPreview = null; scanObservation = null
        saved["routes"] = ArrayList(stack); notice = null; scanProgress = null; conflict = false
        refresh()
    }
    val targetId get() = route.substringAfter(':', identity.userId)
    /** The account of this page, once it is read. */
    val target get() = targetPermissions?.takeIf { it.user_id == targetId }
    val canAdmin get() = permissions?.admin == true
    fun allowed(permission: String) = permissions?.has(permission) == true
    /** Whether they may see a part of the server's own page. */
    val seesServer get() = permissions?.hasAny(AdminRights.SERVER) == true
    val managesLibraries get() = permissions?.hasAny(AdminRights.LIBRARIES) == true
    /** The same as [allowed], for the account of this page. */
    fun allowedHere(permission: String) = canAdmin || allowed(permission) && target?.let { permissions?.mayTouch(it) } == true

    /** Whether they may change what this page shows. */
    val mayChange get() = when (route.substringBefore(':')) {
        "user" -> if (targetId == "new") allowed("users:create") else allowedHere("users:update") || allowedHere("users:manage_roles")
        "content" -> allowedHere("users:manage_roles")
        // Administrators may do everything, and nobody takes a right from themselves.
        "permissions" -> allowed("users:manage_roles") && targetId != identity.userId && target?.admin == false
        "sessions" -> targetId == identity.userId || allowedHere("users:update")
        "library" -> allowed(if (targetId == "new") "libraries:create" else "libraries:update")
        "security" -> allowed("server:update_settings")
        else -> true
    }
    /** Why they may not, once that is known. */
    val readOnly: String? get() = when {
        mayChange || permissions == null -> null
        target?.admin == true -> "Only an administrator can change an administrator."
        target == null && route.substringBefore(':') in setOf("user", "content") -> null
        else -> "You can see this, but not change it."
    }
    /** An administrator has to lose that role first, whoever wants to delete the account. */
    val mayDelete get() = allowed("users:delete") && targetId != identity.userId && target?.admin == false
    private fun execute(write: Boolean = true, refreshing: Boolean = false, block: suspend () -> Unit) {
        if (busy || !transport.isCurrent(identity)) return
        busy = true; mutating = write; notice = null; error = false; refreshFailed = false
        viewModelScope.launch {
            try { block() } catch (_: SupersededRoute) { /* The return route requests its own fresh load. */ } catch (e: CancellationException) { throw e } catch (e: Exception) {
                if (transport.isCurrent(identity)) {
                    // A password rejection may also use 401 while the session remains valid.
                    // Read the current identity before offering sign-in; never replay the write.
                    if ((e as? AdminFailure)?.status == 401) {
                        val current = runCatching { transport.request(identity, "/users/me") }
                        if ((current.exceptionOrNull() as? AdminFailure)?.status == 401) mustSignIn = true
                    }
                    if (!transport.isCurrent(identity)) return@launch
                    notice = if (mustSignIn) "This session has ended. Sign in with your password to continue."
                        else (e as? AdminFailure)?.message ?: "Couldn't read the server response. Refresh and try again."
                    error = true
                    refreshFailed = refreshing
                }
            } finally { busy = false; mutating = false; if (refreshPending) { refreshPending = false; refresh() } }
        }
    }
    private suspend fun readPermissions() { permissions = transport.read(identity, "/users/${identity.userId}/permissions") }
    fun refresh() = execute(write = false, refreshing = true) {
        val page = route; val generation = routeGeneration
        try { readPermissions(); checkRoute(page, generation); load(page, generation) } catch (e: AdminFailure) {
            checkRoute(page, generation)
            if (e.status == 401) {
                permissions = null; users = emptyList(); roles = emptyList(); targetPermissions = null
                content = null; sessions = emptyList(); devices = emptyList(); trusted = emptyList(); libraries = emptyList(); security = null
                mustSignIn = true
            } else if (e.status == 403) {
                // A denied destination does not invalidate the authenticated account or its drafts.
                when (page.substringBefore(':')) {
                    "users", "user" -> users = emptyList()
                    "roles", "permissions" -> { roles = emptyList(); permissionCatalogue = emptyList(); targetPermissions = null }
                    "content" -> content = null
                    "sessions" -> sessions = emptyList()
                    "libraries", "library" -> libraries = emptyList()
                    "security" -> security = null
                }
            }
            throw e
        }
    }
    private fun checkRoute(page: String, generation: Long) {
        if (route != page || routeGeneration != generation || !transport.isCurrent(identity)) throw SupersededRoute()
    }
    private suspend inline fun <reified T> pageRead(page: String, generation: Long, path: String): T {
        val result = transport.read<T>(identity, path); checkRoute(page, generation); return result
    }
    private suspend fun pageRequest(page: String, generation: Long, path: String): JsonElement {
        val result = transport.request(identity, path); checkRoute(page, generation); return result
    }
    private suspend fun pageUsers(page: String, generation: Long): List<AdminUser> {
        val result = transport.users(identity); checkRoute(page, generation); return result
    }
    private suspend fun load(page: String, generation: Long = routeGeneration) {
        val id = page.substringAfter(':', identity.userId)
        when {
            page == "account" -> Unit
            // What it shows is asked for by ServerWatch, again and again.
            page == "server" -> requireAny(AdminRights.SERVER)
            page == "profile" -> {
                val me = pageRequest(page, generation, "/users/me").objectValue()
                profileDisplayName = me.text("display_name")
                seed(page, AdminDraft(mapOf("display_name" to me.text("display_name"))))
            }
            page == "users" -> { requirePermission("users:read"); users = pageUsers(page, generation) }
            page.startsWith("user:") -> {
                requirePermission("users:read"); users = pageUsers(page, generation)
                if (allowed("users:manage_roles")) roles = pageRead<AdminRoles>(page, generation, "/roles").roles
                if (id == "new") seed(page, AdminDraft(mapOf("is_active" to "true")))
                else {
                    val user = users.firstOrNull { it.id == id } ?: throw AdminFailure(404, "This account no longer exists.")
                    targetPermissions = pageRead(page, generation, "/users/$id/permissions")
                    seed(page, AdminDraft(mapOf("username" to user.username, "display_name" to user.display_name, "email" to user.email.orEmpty(), "avatar_url" to user.avatar_url.orEmpty(), "is_active" to user.is_active.toString()), targetPermissions!!.roles.map { it.id }.toSet()))
                }
            }
            page.startsWith("content:") -> {
                requirePermission("users:read"); targetPermissions = pageRead(page, generation, "/users/$id/permissions")
                content = pageRead(page, generation, "/admin/users/$id/content-access")
                libraries = pageRead(page, generation, "/libraries")
                seed(page, AdminDraft(mapOf("all_libraries" to content!!.all_libraries.toString()), content!!.library_ids.toSet(), content!!.revision))
            }
            page.startsWith("permissions:") -> {
                requirePermission("users:manage_roles"); targetPermissions = pageRead(page, generation, "/users/$id/permissions")
                permissionCatalogue = pageRead(page, generation, "/permissions")
            }
            page == "roles" -> { requirePermission("users:manage_roles"); roles = pageRead<AdminRoles>(page, generation, "/roles").roles }
            page.startsWith("sessions:") -> {
                if (id != identity.userId) { requirePermission("users:read"); targetPermissions = pageRead(page, generation, "/users/$id/permissions") }
                sessions = pageRead(page, generation, sessionPath(id))
            }
            page == "devices" -> { devices = pageRead(page, generation, "/auth/device/list"); trusted = pageRead(page, generation, "/auth/device/trusted") }
            page == "libraries" -> { requireAny(AdminRights.LIBRARIES); libraries = pageRead(page, generation, "/libraries") }
            page.startsWith("library:") -> {
                requireAny(AdminRights.LIBRARIES); libraries = pageRead(page, generation, "/libraries")
                if (id == "new") seed(page, AdminDraft(mapOf("library_type" to "Movies", "enabled" to "true", "auto_scan" to "true", "watch_for_changes" to "true", "scan_interval_minutes" to "60", "max_retry_attempts" to "3", "movie_ref_batch_size" to "250")))
                else {
                    val l = libraries.firstOrNull { it.id == id } ?: throw AdminFailure(404, "This library no longer exists.")
                    seed(page, AdminDraft(mapOf("name" to l.name, "library_type" to l.library_type, "paths" to l.paths.joinToString("\n"), "enabled" to l.enabled.toString(), "auto_scan" to l.auto_scan.toString(), "watch_for_changes" to l.watch_for_changes.toString(), "analyze_on_scan" to l.analyze_on_scan.toString(), "scan_interval_minutes" to l.scan_interval_minutes.toString(), "max_retry_attempts" to l.max_retry_attempts.toString(), "movie_ref_batch_size" to l.movie_ref_batch_size.toString())))
                }
            }
            page.startsWith("scans:") -> { requirePermission("libraries:scan"); readScanPage(page, generation) }
            page == "security" -> { requirePermission("server:read_settings"); security = pageRequest(page, generation, "/admin/security/password-policy").objectValue(); seed(page, securityDraft(security!!)) }
            page.startsWith("folders:") -> { requireAny(AdminRights.FOLDERS); browser = pageRead(page, generation, "/admin/media/root-browser?path=" + URLEncoder.encode(page.substringAfter(':'), "UTF-8")) }
        }
    }
    private fun requireAny(names: List<String>) { if (permissions?.hasAny(names) != true) throw AdminFailure(403, "You don't have permission for this action.") }
    private fun requirePermission(name: String) = requireAny(listOf(name))
    private fun sessionPath(id: String) = if (id == identity.userId) "/users/sessions" else "/admin/users/$id/sessions"
    fun signOutAll(onSignedOut: () -> Unit) = execute {
        transport.request(identity, "/auth/logout-everywhere", "POST")
        onSignedOut()
    }
    fun saveProfile(currentPassword: String, password: String) = execute {
        val d = drafts["profile"] ?: throw AdminFailure(null, "Reload your profile before saving.")
        val write = runCatching { transport.request(identity, "/users/me", "PUT", payload("display_name" to d.text("display_name"), "current_password" to currentPassword.takeIf { password.isNotEmpty() }, "new_password" to password.takeIf { it.isNotEmpty() })) }
        if (password.isNotEmpty() && (write.isSuccess || (write.exceptionOrNull() as? AdminFailure)?.uncertain == true)) {
            mustSignIn = true; error = write.isFailure; notice = if (write.isSuccess) "Password changed. Sign in again." else "The password result is uncertain. Sign in to check it."; return@execute
        }
        val me = transport.request(identity, "/users/me").objectValue()
        if (write.isSuccess && me.text("display_name") == d.text("display_name")) { profileDisplayName = me.text("display_name"); notice = "Profile saved."; forget("profile"); seed("profile", d) }
        else { write.getOrThrow(); throw AdminFailure(null, "The saved profile differs from this draft. Your draft is retained.") }
    }
    fun saveUser(password: String) = execute {
        val page = route; val id = targetId; val d = drafts[page] ?: throw AdminFailure(null, "Reload this form before saving."); val creating = id == "new"
        requirePermission(if (creating) "users:create" else "users:update")
        val username = d.text("username").trim().lowercase()
        if (creating) {
            if (username.isEmpty() || d.text("display_name").isBlank() || password.isBlank()) throw AdminFailure(null, "Enter a username, display name, and password.")
            users = transport.users(identity)
            val intendedUsername = if (pendingUser) saved.get<String>("pendingUsername") ?: username else username
            val match = users.firstOrNull { it.username == intendedUsername }
            if (match != null) { createMatch = match.id; pendingUser = false; saved["pendingUser"] = false; throw AdminFailure(409, "An account with this username exists. Open it to review its saved details.") }
        }
        val body = payload("username" to if (creating) username else null, "display_name" to d.text("display_name"), "email" to d.text("email"), "avatar_url" to d.text("avatar_url"), "is_active" to d.flag("is_active"), "role_ids" to d.selected.takeIf { allowed("users:manage_roles") }, (if (creating) "password" else "new_password") to password.takeIf { it.isNotEmpty() })
        if (creating) { pendingUser = true; saved["pendingUser"] = true; saved["pendingUsername"] = username }
        val write = runCatching { transport.request(identity, if (creating) "/users" else "/users/$id", if (creating) "POST" else "PUT", body) }
        users = transport.users(identity)
        val actual = users.firstOrNull { if (creating) it.username == username else it.id == id }
        if (actual == null) { write.getOrThrow(); throw AdminFailure(null, "Couldn't confirm the saved account. Your draft is retained.") }
        targetPermissions = transport.read(identity, "/users/${actual.id}/permissions")
        createMatch = if (creating) actual.id else null
        pendingUser = false; saved["pendingUser"] = false
        val matches = actual.display_name == d.text("display_name") && actual.email.orEmpty() == d.text("email") && actual.avatar_url.orEmpty() == d.text("avatar_url") && actual.is_active == d.flag("is_active") && (!allowed("users:manage_roles") || (creating && d.selected.isEmpty()) || targetPermissions!!.roles.map { it.id }.toSet() == d.selected)
        if (write.isFailure) {
            // A refusal says why. Anything else leaves open what was saved.
            (write.exceptionOrNull() as? AdminFailure)?.takeUnless { it.uncertain }?.let { throw it }
            notice = if (password.isNotEmpty()) "Account reloaded. Password result is uncertain; enter a new password only if you want to reset it again." else "Account reloaded. Review the saved details before making another change."
            error = true
        } else if (!matches) throw AdminFailure(null, "The saved account differs from this draft. Review it before saving again.")
        else { notice = if (creating) "Account created and verified. Open the saved account to continue." else "Account saved and verified." }
    }
    fun saveRoles() = execute {
        requirePermission("users:manage_roles"); val page = route; val id = targetId; val selected = draft(page).selected
        val write = runCatching { transport.request(identity, "/users/$id/roles", "PUT", JsonArray(selected.map(::JsonPrimitive))) }
        targetPermissions = transport.read(identity, "/users/$id/permissions")
        if (targetPermissions!!.roles.map { it.id }.toSet() == selected) notice = "Roles saved and verified."
        else { write.getOrThrow(); throw AdminFailure(null, "Saved roles differ from your selection. Your draft is retained.") }
    }
    fun deleteUser() = execute {
        requirePermission("users:delete"); val id = targetId
        val write = runCatching { transport.request(identity, "/users/$id", "DELETE") }
        users = transport.users(identity)
        if (users.any { it.id == id }) { write.getOrThrow(); throw AdminFailure(null, "The account is still present.") }
        forget("user:$id"); stack = listOf("account", "users"); route = "users"; saved["routes"] = ArrayList(stack); notice = "Account deleted."
    }
    fun saveContent() = execute {
        requirePermission("users:manage_roles"); val page = route; val d = draft(page); val id = targetId
        val write = runCatching { transport.request(identity, "/admin/users/$id/content-access", "PUT", payload("expected_revision" to d.revision, "all_libraries" to d.flag("all_libraries"), "library_ids" to d.selected)) }
        content = transport.read(identity, "/admin/users/$id/content-access")
        if (write.isSuccess && content!!.all_libraries == d.flag("all_libraries") && (d.flag("all_libraries") || content!!.library_ids.toSet() == d.selected)) {
            putDraft(page, d.copy(revision = content!!.revision)); notice = "Library access saved."
        } else { conflict = content!!.revision != d.revision; write.getOrThrow(); throw AdminFailure(null, "Saved access differs from this draft. Review the latest access.") }
    }
    fun acceptContentRevision(keepDraft: Boolean) {
        val latest = content ?: return
        putDraft(route, if (keepDraft) draft().copy(revision = latest.revision) else AdminDraft(mapOf("all_libraries" to latest.all_libraries.toString()), latest.library_ids.toSet(), latest.revision)); conflict = false; notice = "Latest access reviewed. Save to apply your selection."
    }
    fun overridePermission(permission: String, granted: Boolean, reason: String) = execute {
        requirePermission("users:manage_roles"); val id = targetId
        val write = runCatching { transport.request(identity, "/users/$id/permissions/override", "POST", payload("user_id" to id, "permission" to permission, "granted" to granted, "reason" to reason)) }
        targetPermissions = transport.read(identity, "/users/$id/permissions")
        if (targetPermissions!!.permissions[permission] == granted) notice = "Permission updated." else { write.getOrThrow(); throw AdminFailure(null, "Couldn't confirm this permission. Your selection is retained.") }
    }
    fun revokeSession(id: String) = execute {
        if (targetId != identity.userId) requirePermission("users:update")
        val path = sessionPath(targetId)
        val write = runCatching { transport.request(identity, "$path/$id", "DELETE") }
        sessions = transport.read(identity, path)
        if (sessions.none { it.id == id }) notice = "Session signed out." else { write.getOrThrow(); throw AdminFailure(null, "This session is still active. Refresh before trying again.") }
    }
    fun renameDevice(id: String, name: String) = execute {
        require(name.isNotBlank()) { "Enter a device name." }
        transport.request(identity,"/auth/device/list","PATCH",payload("device_id" to id,"device_name" to name.trim()))
        load("devices");notice="Device name saved."
    }
    internal fun deviceRemoval(id: String, action: AdminDeviceAction): AdminDeviceRemoval? {
        if (route != "devices" || mustSignIn || !transport.isCurrent(identity)) return null
        val row = deviceRows.singleOrNull { it.device.id == id } ?: return null
        if (action != AdminDeviceAction.Remove && row.device.status.equals("revoked", true)) return null
        if (action == AdminDeviceAction.ForgetTrust && !row.remembered) return null
        return AdminDeviceRemoval(row, action)
    }
    internal fun acceptsDeviceRemoval(removal: AdminDeviceRemoval): Boolean =
        removal.target.owner == identity && deviceRemoval(removal.target.device.id, removal.action) == removal

    internal fun confirmDeviceRemoval(removal: AdminDeviceRemoval) = execute {
        if (!acceptsDeviceRemoval(removal)) return@execute
        val id = removal.target.device.id
        val write = runCatching {
            transport.request(identity, removal.action.path, "POST", payload("device_id" to id))
        }
        if (!transport.isCurrent(identity)) return@execute
        // An acknowledged change on this device ended the very session used for the write.
        if (removal.target.isCurrent && write.isSuccess && write.getOrNull() == JsonNull) {
            devices = emptyList()
            trusted = emptyList()
            mustSignIn = true
            notice = "This session has ended. Sign in with your password to continue."
            return@execute
        }
        load("devices")
        val verified = when (removal.action) {
            AdminDeviceAction.Remove -> devices.none { it.id == id } && trusted.none { it.device_id == id }
            AdminDeviceAction.Revoke -> devices.none { it.id == id && !it.status.equals("revoked", true) }
            AdminDeviceAction.ForgetTrust -> trusted.none { it.device_id == id }
        }
        if (!verified) {
            write.getOrThrow()
            throw AdminFailure(null, "Couldn't confirm the change. Refresh before trying again.")
        }
        notice = when (removal.action) {
            AdminDeviceAction.Remove -> "Device removed. Its name is available again."
            AdminDeviceAction.Revoke -> "Device access revoked."
            AdminDeviceAction.ForgetTrust -> "Trust forgotten."
        }
    }
    fun saveLibrary() = execute {
        val page = route; val id = targetId; val d = drafts[page] ?: throw AdminFailure(null, "Reload this form before saving."); val creating = id == "new"
        requirePermission(if (creating) "libraries:create" else "libraries:update")
        val paths = d.text("paths").lines().map { it.trim() }.filter { it.isNotEmpty() }
        // One that has no folder gets its titles from elsewhere.
        val needsNone = libraries.any { it.id == id && it.paths.isEmpty() }
        if (d.text("name").isBlank() || paths.isEmpty() && !needsNone) throw AdminFailure(null, "Enter a name and at least one folder.")
        fun number(key: String) = d.text(key).toIntOrNull()?.takeIf { it >= 0 } ?: throw AdminFailure(null, "Enter a valid number for ${key.replace('_', ' ')}.")
        if (creating && d.text("saved_id").isNotBlank()) { createMatch = d.text("saved_id"); throw AdminFailure(null, "This library is already saved. Open it to continue.") }
        if (creating && pendingLibrary) {
            libraries = transport.read(identity, "/libraries")
            val intent = saved.get<String>("pendingLibraryDraft")?.let { json.decodeFromString<AdminDraft>(it) } ?: d
            val intentPaths = intent.text("paths").lines().map { it.trim() }.filter { it.isNotEmpty() }
            val matches = libraries.filter { it.name == intent.text("name") && it.paths == intentPaths && it.library_type == intent.text("library_type") }
            if (matches.isNotEmpty()) { createMatch = matches.singleOrNull()?.id; throw AdminFailure(null, if (matches.size == 1) "A matching library is saved. Open it to review the configuration." else "Several libraries match this draft. Review the library list before creating another.") }
        }
        val body = payload("name" to d.text("name"), "library_type" to d.text("library_type").takeIf { creating }, "paths" to paths, "scan_interval_minutes" to number("scan_interval_minutes"), "enabled" to d.flag("enabled"), "auto_scan" to d.flag("auto_scan"), "watch_for_changes" to d.flag("watch_for_changes"), "analyze_on_scan" to d.flag("analyze_on_scan"), "max_retry_attempts" to number("max_retry_attempts"), "movie_ref_batch_size" to number("movie_ref_batch_size"), "start_scan" to false.takeIf { creating })
        if (creating) { pendingLibrary = true; saved["pendingLibrary"] = true; saved["pendingLibraryDraft"] = json.encodeToString(d) }
        val write = runCatching { transport.request(identity, if (creating) "/libraries" else "/libraries/$id", if (creating) "POST" else "PUT", body) }
        libraries = transport.read(identity, "/libraries")
        val actual = if (creating) libraries.filter { it.name == d.text("name") && it.paths == paths && it.library_type == d.text("library_type") }.singleOrNull() else libraries.firstOrNull { it.id == id }
        if (actual == null) { write.getOrThrow(); throw AdminFailure(null, "Couldn't confirm the saved library. Your draft is retained.") }
        createMatch = actual.id.takeIf { creating }
        if (actual.name != d.text("name") || actual.paths != paths || actual.enabled != d.flag("enabled") || actual.auto_scan != d.flag("auto_scan") || actual.watch_for_changes != d.flag("watch_for_changes") || actual.analyze_on_scan != d.flag("analyze_on_scan") || actual.scan_interval_minutes != number("scan_interval_minutes") || actual.max_retry_attempts != number("max_retry_attempts") || actual.movie_ref_batch_size != number("movie_ref_batch_size")) { write.getOrThrow(); throw AdminFailure(null, "The saved configuration differs from this draft. Your draft is retained.") }
        pendingLibrary = false; saved["pendingLibrary"] = false
        if (creating) putDraft(page, d.with("saved_id", actual.id))
        notice = if (write.isSuccess) "Library configuration saved. Start a scan when ready." else "Configuration is saved, but the library service reported a problem. Save again to retry applying it."
        error = write.isFailure
    }
    fun deleteLibrary() = execute {
        requirePermission("libraries:delete"); val id = targetId
        val write = runCatching { transport.request(identity, "/libraries/$id", "DELETE") }
        libraries = transport.read(identity, "/libraries")
        if (libraries.any { it.id == id }) { write.getOrThrow(); throw AdminFailure(null, "The library is still present.") }
        forget("library:$id"); stack = listOf("account", "libraries"); route = "libraries"; saved["routes"] = ArrayList(stack); notice = "Library removed."
    }
    internal fun scanTarget(): AdminScanTarget? = if (route.startsWith("scans:") && transport.isCurrent(identity))
        AdminScanTarget(identity, targetId, routeGeneration, scanObservation?.receipt?.commandId) else null
    private fun scanGuard(target: AdminScanTarget, mutation: Boolean = false) {
        checkRoute("scans:${target.library}", target.visit)
        if (target.identity != identity || !transport.isCurrent(identity)) throw SupersededRoute()
        requirePermission("libraries:scan")
        if (mutation && libraries.firstOrNull { it.id == target.library }?.enabled == false) throw AdminFailure(null, "This library is disabled.")
    }
    private suspend fun scanPermission(target: AdminScanTarget) {
        scanGuard(target)
        val latest = pageRead<AdminPermissions>("scans:${target.library}", target.visit, "/users/${identity.userId}/permissions")
        permissions = latest
        scanGuard(target)
    }
    private suspend fun readScanPage(page: String, generation: Long) {
        val id = page.substringAfter(':')
        val target = AdminScanTarget(identity, id, generation, null)
        scanRecovery.migrate(id, draft("scan-intent:$id")); scanGuard(target)
        scanObservation = scanRecovery.local(id); scanGuard(target)
        val observation = scanRecovery.check(id, { scanGuard(target) })
        publishScans(target, observation)
    }
    private suspend fun publishScans(target: AdminScanTarget, observation: AdminScanObservation) {
        scanGuard(target)
        scanObservation = observation
        val rows = scanRecovery.list(target.library) { scanGuard(target) }
        scanGuard(target)
        val current = observation.run?.let { run -> AdminScan(scan_id = run.scanId, library_id = target.library,
            correlation_id = run.canonical, status = run.status, sequence = run.sequence,
            completed_items = run.completed ?: 0, total_items = run.total ?: 0, failed_items = run.failed ?: 0) }
        scans = if (current == null || observation.savedTerminal) rows else (listOf(current) + rows).distinctBy { it.scan_id }
    }
    internal fun checkScan(target: AdminScanTarget, previous: String? = null) = execute(write = false) {
        scanGuard(target); scanPermission(target)
        val observation = scanRecovery.check(target.library, { scanGuard(target) }, previous)
        publishScans(target, observation)
        notice = observation.run?.let { "${if (observation.savedTerminal) "Last observed " else "Scan "}${it.status}." }
            ?: if (observation.receipt?.dispatched == true) "Original outcome unresolved. The original request is retained." else "This request has not been sent."
    }
    /** Kept for deliberate current-route callers; production buttons capture scanTarget. */
    fun startScan() { scanTarget()?.let(::startScan) }
    internal fun startScan(target: AdminScanTarget) = execute {
        if (scanPreview != null) throw SupersededRoute()
        scanGuard(target, true); scanPermission(target)
        try {
            val observation = scanRecovery.start(target.library, target.command) { scanGuard(target, true) }
            publishScans(target, observation)
            notice = observation.run?.let { "Scan ${it.status}." } ?: "Original result unresolved. Check its status."
        } catch (e: Exception) {
            if (e is CancellationException || e is SupersededRoute) throw e
            scanGuard(target)
            scanObservation = scanRecovery.local(target.library); scanGuard(target)
            throw e
        }
    }
    internal fun prepareScan(target: AdminScanTarget) {
        if (busy || scanPreview != null || !transport.isCurrent(identity)) return
        try { scanGuard(target, true) } catch (_: Exception) { return }
        val preview = AdminScanPreview(UUID.randomUUID().toString(), target)
        scanPreview = preview
        execute(write = false) {
            fun guard() { scanGuard(target, true); if (scanPreview?.id != preview.id) throw SupersededRoute() }
            try {
                scanPermission(target); guard()
                val observation = scanRecovery.check(target.library, ::guard)
                guard(); scanObservation = observation
                if (observation.consent == null) throw AdminFailure(null, "The original or active scan state cannot yet authorize a separate request. Nothing was cleared.")
                scanPreview = preview.copy(target = target.copy(command = observation.receipt?.commandId), observation = observation)
            } catch (e: Exception) {
                if (scanPreview?.id == preview.id) scanPreview = null
                throw e
            }
        }
    }
    internal fun cancelScanPreview(id: String) { if (scanPreview?.id == id) scanPreview = null }
    internal fun confirmScanPreview(expected: AdminScanPreview) {
        if (busy || scanPreview != expected || expected.observation?.consent == null || !transport.isCurrent(identity)) return
        try { scanGuard(expected.target, true) } catch (_: Exception) { return }
        val consent = expected.observation.consent ?: return
        scanPreview = null
        execute {
            val target = expected.target; scanGuard(target, true); scanPermission(target)
            try {
                val observation = scanRecovery.separate(target.library, target.command, consent) { scanGuard(target, true) }
                publishScans(target, observation)
                notice = observation.run?.let { "Scan ${it.status}. The previous request is retained." } ?: "Original result unresolved. Check its status."
            } catch (e: Exception) {
                if (e is CancellationException || e is SupersededRoute) throw e
                scanGuard(target)
                scanObservation = scanRecovery.local(target.library); scanGuard(target)
                throw e
            }
        }
    }
    fun scanCommand(scan: AdminScan, command: String) = execute {
        if (scanPreview != null) throw SupersededRoute()
        val target = scanTarget() ?: throw SupersededRoute()
        scanGuard(target); scanPermission(target)
        if (scan.library_id != target.library) throw SupersededRoute()
        val write = runCatching { transport.request(identity, "/libraries/${scan.library_id}/scans:$command", "POST", payload("scan_id" to scan.scan_id)) }
        scanGuard(target)
        val observation = scanRecovery.check(target.library, { scanGuard(target) })
        publishScans(target, observation); write.getOrThrow()
        notice = "${command.replaceFirstChar { it.uppercase() }} requested. Refresh to check progress."
    }
    fun scanDetails(scan: AdminScan) = execute(write = false) {
        val page = route; val generation = routeGeneration
        requirePermission("libraries:scan")
        if (page != "scans:${scan.library_id}") throw AdminFailure(null, "Reopen this library's scan history to view progress.")
        scanProgress = null
        // Only the latest snapshot is displayed; event histories can be hundreds of MB.
        val doc = try {
            pageRequest(page, generation, "/scan/progress?scan_id=${URLEncoder.encode(scan.scan_id, "UTF-8")}").objectValue()
        } catch (failure: AdminFailure) {
            checkRoute(page, generation); throw failure
        }
        val latestValue = doc["latest"]
        if (latestValue != null && latestValue != JsonNull && latestValue !is JsonObject) {
            throw AdminFailure(null, "The server returned unreadable scan progress. Refresh the history and try again.")
        }
        val latest = latestValue as? JsonObject
        if (doc.text("scan_id") != scan.scan_id || (latest != null &&
            (latest.text("scan_id") != scan.scan_id || latest.text("library_id") != scan.library_id))) {
            throw AdminFailure(null, "The server returned progress for a different scan. Refresh the history and try again.")
        }
        scanProgress = if (latest == null) "No progress events yet." else "${latest.text("status").replaceFirstChar { it.uppercase() }} · ${latest.text("completed_items")} of ${latest.text("total_items")} items · ${latest.text("failed_items")} failed · ${latest.text("needs_attention_items")} need attention."
    }
    private fun securityDraft(source: JsonObject): AdminDraft = AdminDraft(source.flatMap { (group, value) -> (value as? JsonObject).orEmpty().mapNotNull { (key, v) -> (v as? JsonPrimitive)?.let { "$group.$key" to it.content } } }.toMap())
    fun saveSecurity() = execute {
        requirePermission("server:update_settings"); val original = security ?: throw AdminFailure(null, "Reload security settings first."); val d = draft("security")
        val groups = setOf("admin_password_policy", "user_password_policy", "pin_policy", "device_trust_policy")
        val body = buildJsonObject { groups.forEach { group ->
            put(group, buildJsonObject { original[group]!!.jsonObject.forEach { (key, v) ->
                if (v is JsonPrimitive && (v.booleanOrNull != null || v.intOrNull != null)) {
                    val text = d.text("$group.$key")
                    if (v.booleanOrNull != null) put(key, text == "true") else put(key, text.toIntOrNull() ?: throw AdminFailure(null, "Enter a valid number for ${key.replace('_', ' ')}."))
                }
            } })
        } }
        val write = runCatching { transport.request(identity, "/admin/security/password-policy", "PUT", body) }
        security = transport.request(identity, "/admin/security/password-policy").objectValue()
        val matches = body.all { (group, fields) -> fields.jsonObject.all { (key, value) -> security?.get(group)?.jsonObject?.get(key) == value } }
        if (matches) notice = "Security settings saved and verified." else { write.getOrThrow(); throw AdminFailure(null, "Saved settings differ from your draft. Reload to review them.") }
    }
    fun chooseFolder() {
        val folder = browser ?: return; val libraryRoute = stack.lastOrNull { it.startsWith("library:") } ?: return
        val full = folder.media_root.trimEnd('/') + if (folder.current_path.isEmpty()) "" else "/" + folder.current_path
        val d = draft(libraryRoute); putDraft(libraryRoute, d.with("paths", (d.text("paths").lines().filter { it.isNotBlank() } + full).distinct().joinToString("\n")))
        stack = stack.take(stack.indexOfLast { it == libraryRoute } + 1); route = libraryRoute; saved["routes"] = ArrayList(stack)
    }
}
