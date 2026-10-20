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
class AdminWorkspace(private val saved: SavedStateHandle, val transport: AdminTransport, val identity: AdminIdentity) : ViewModel() {
    private val json = transport.json
    var route by mutableStateOf("account"); private set
    var profileDisplayName by mutableStateOf<String?>(null); private set
    private var stack = listOf("account")
    var busy by mutableStateOf(false); private set
    var notice by mutableStateOf<String?>(null); private set
    var error by mutableStateOf(false); private set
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
            saved.keys().forEach { saved.remove<Any>(it) }
            saved["owner"] = json.encodeToString(identity)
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
    fun open(next: String) { if (busy) return; stack = stack + next; route = next; routeGeneration++; saved["routes"] = ArrayList(stack); notice = null; scanProgress = null; conflict = false; createMatch = null; refresh() }
    fun back(): Boolean {
        if (stack.size <= 1) return false
        if (busy && mutating) return true
        stack = stack.dropLast(1); route = stack.last(); routeGeneration++
        saved["routes"] = ArrayList(stack); notice = null; scanProgress = null; conflict = false
        if (busy) refreshPending = true else refresh()
        return true
    }
    fun overview() {
        if (busy) return
        stack = listOf("account"); route = "account"; routeGeneration++
        saved["routes"] = ArrayList(stack); notice = null; scanProgress = null; conflict = false
        refresh()
    }
    val targetId get() = route.substringAfter(':', identity.userId)
    val canAdmin get() = permissions?.admin == true
    val managesUsers get() = listOf("users:create", "users:update", "users:delete", "users:manage_roles").any(::allowed)
    fun allowed(permission: String) = permissions?.has(permission) == true
    private fun execute(write: Boolean = true, block: suspend () -> Unit) {
        if (busy || !transport.isCurrent(identity)) return
        busy = true; mutating = write; notice = null; error = false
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
                }
            } finally { busy = false; mutating = false; if (refreshPending) { refreshPending = false; refresh() } }
        }
    }
    private suspend fun readPermissions() { permissions = transport.read(identity, "/users/${identity.userId}/permissions") }
    fun refresh() = execute(write = false) {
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
            page == "profile" -> {
                val me = pageRequest(page, generation, "/users/me").objectValue()
                profileDisplayName = me.text("display_name")
                seed(page, AdminDraft(mapOf("display_name" to me.text("display_name"))))
            }
            page == "users" -> { requireUserManagement(); requirePermission("users:read"); users = pageUsers(page, generation) }
            page.startsWith("user:") -> {
                requireUserManagement(); users = pageUsers(page, generation)
                if (allowed("users:manage_roles")) roles = pageRead<AdminRoles>(page, generation, "/roles").roles
                if (id == "new") seed(page, AdminDraft(mapOf("is_active" to "true")))
                else {
                    val user = users.firstOrNull { it.id == id } ?: throw AdminFailure(404, "This account no longer exists.")
                    targetPermissions = pageRead(page, generation, "/users/$id/permissions")
                    seed(page, AdminDraft(mapOf("username" to user.username, "display_name" to user.display_name, "email" to user.email.orEmpty(), "avatar_url" to user.avatar_url.orEmpty(), "is_active" to user.is_active.toString()), targetPermissions!!.roles.map { it.id }.toSet()))
                }
            }
            page.startsWith("content:") -> {
                checkAdmin(); content = pageRead(page, generation, "/admin/users/$id/content-access")
                libraries = pageRead(page, generation, "/libraries")
                seed(page, AdminDraft(mapOf("all_libraries" to content!!.all_libraries.toString()), content!!.library_ids.toSet(), content!!.revision))
            }
            page.startsWith("permissions:") -> {
                requirePermission("users:manage_roles"); targetPermissions = pageRead(page, generation, "/users/$id/permissions")
                permissionCatalogue = pageRead(page, generation, "/permissions")
            }
            page == "roles" -> { requirePermission("users:manage_roles"); roles = pageRead<AdminRoles>(page, generation, "/roles").roles }
            page.startsWith("sessions:") -> { if (id != identity.userId) checkAdmin(); sessions = pageRead(page, generation, sessionPath(id)) }
            page == "devices" -> { devices = pageRead(page, generation, "/auth/device/list"); trusted = pageRead(page, generation, "/auth/device/trusted") }
            page == "libraries" -> { requirePermission("libraries:read"); libraries = pageRead(page, generation, "/libraries") }
            page.startsWith("library:") -> {
                requirePermission("libraries:read"); libraries = pageRead(page, generation, "/libraries")
                if (id == "new") seed(page, AdminDraft(mapOf("library_type" to "Movies", "enabled" to "true", "auto_scan" to "true", "watch_for_changes" to "true", "scan_interval_minutes" to "60", "max_retry_attempts" to "3", "movie_ref_batch_size" to "250")))
                else {
                    val l = libraries.firstOrNull { it.id == id } ?: throw AdminFailure(404, "This library no longer exists.")
                    seed(page, AdminDraft(mapOf("name" to l.name, "library_type" to l.library_type, "paths" to l.paths.joinToString("\n"), "enabled" to l.enabled.toString(), "auto_scan" to l.auto_scan.toString(), "watch_for_changes" to l.watch_for_changes.toString(), "analyze_on_scan" to l.analyze_on_scan.toString(), "scan_interval_minutes" to l.scan_interval_minutes.toString(), "max_retry_attempts" to l.max_retry_attempts.toString(), "movie_ref_batch_size" to l.movie_ref_batch_size.toString())))
                }
            }
            page.startsWith("scans:") -> loadScans(page, generation)
            page == "security" -> { checkAdmin(); security = pageRequest(page, generation, "/admin/security/password-policy").objectValue(); seed(page, securityDraft(security!!)) }
            page.startsWith("folders:") -> browser = pageRead(page, generation, "/admin/media/root-browser?path=" + URLEncoder.encode(page.substringAfter(':'), "UTF-8"))
        }
    }
    private fun requireUserManagement() { if (!managesUsers) throw AdminFailure(403, "You don't have permission to manage accounts.") }
    private fun checkAdmin() { if (!canAdmin) throw AdminFailure(403, "You don't have access to administration.") }
    private fun requirePermission(name: String) { if (!allowed(name)) throw AdminFailure(403, "You don't have permission for this action.") }
    private fun sessionPath(id: String) = if (id == identity.userId) "/users/sessions" else "/admin/users/$id/sessions"
    fun signOutAll(onSignedOut: () -> Unit) = execute {
        transport.request(identity, "/auth/logout", "POST")
        onSignedOut()
    }
    fun saveProfile(currentPassword: String, password: String) = execute {
        val d = drafts["profile"] ?: throw AdminFailure(null, "Reload your profile before saving.")
        val write = runCatching { transport.request(identity, "/users/me", "PUT", payload("display_name" to d.text("display_name"), "current_password" to currentPassword.takeIf { password.isNotEmpty() }, "new_password" to password.takeIf { it.isNotEmpty() })) }
        if (password.isNotEmpty() && (write.isSuccess || (write.exceptionOrNull() as? AdminFailure)?.uncertain == true)) {
            mustSignIn = true; notice = if (write.isSuccess) "Password changed. Sign in again." else "The password result is uncertain. Sign in to check it."; return@execute
        }
        val me = transport.request(identity, "/users/me").objectValue()
        if (write.isSuccess && me.text("display_name") == d.text("display_name")) { profileDisplayName = me.text("display_name"); notice = "Profile saved."; forget("profile"); seed("profile", d) }
        else { write.getOrThrow(); throw AdminFailure(null, "The saved profile differs from this draft. Your draft is retained.") }
    }
    fun saveUser(password: String) = execute {
        requireUserManagement(); val page = route; val id = targetId; val d = drafts[page] ?: throw AdminFailure(null, "Reload this form before saving."); val creating = id == "new"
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
        if (canAdmin) sessions = transport.read(identity, sessionPath(actual.id))
        createMatch = if (creating) actual.id else null
        pendingUser = false; saved["pendingUser"] = false
        val matches = actual.display_name == d.text("display_name") && actual.email.orEmpty() == d.text("email") && actual.avatar_url.orEmpty() == d.text("avatar_url") && actual.is_active == d.flag("is_active") && (!allowed("users:manage_roles") || (creating && d.selected.isEmpty()) || targetPermissions!!.roles.map { it.id }.toSet() == d.selected)
        if (write.isFailure) {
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
        checkAdmin(); val page = route; val d = draft(page); val id = targetId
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
        val path = sessionPath(targetId)
        val write = runCatching { transport.request(identity, "$path/$id", "DELETE") }
        sessions = transport.read(identity, path)
        if (sessions.none { it.id == id }) notice = "Session signed out." else { write.getOrThrow(); throw AdminFailure(null, "This session is still active. Refresh before trying again.") }
    }
    fun revokeDevice(id: String, trustOnly: Boolean) = execute {
        val write = runCatching { transport.request(identity, if (trustOnly) "/auth/device/revoke-trust" else "/auth/device/revoke", "POST", payload("device_id" to id)) }
        load("devices")
        if ((trustOnly && trusted.none { it.device_id == id }) || (!trustOnly && devices.none { it.id == id && !it.status.equals("revoked", true) })) notice = "Device access removed." else { write.getOrThrow(); throw AdminFailure(null, "Device access could not be confirmed. Refresh before trying again.") }
    }
    internal fun deviceRemoval(id: String, trustOnly: Boolean): AdminDeviceRemoval? {
        if (route != "devices" || !transport.isCurrent(identity)) return null
        val row = deviceRows.singleOrNull { it.device.id == id } ?: return null
        if (row.device.status.equals("revoked", true) || trustOnly && !row.remembered) return null
        return AdminDeviceRemoval(row, trustOnly)
    }
    internal fun acceptsDeviceRemoval(removal: AdminDeviceRemoval): Boolean =
        removal.target.owner == identity && deviceRemoval(removal.target.device.id, removal.trustOnly) == removal
    internal fun confirmDeviceRemoval(removal: AdminDeviceRemoval) {
        if (acceptsDeviceRemoval(removal)) revokeDevice(removal.target.device.id, removal.trustOnly)
    }
    fun saveLibrary() = execute {
        val page = route; val id = targetId; val d = drafts[page] ?: throw AdminFailure(null, "Reload this form before saving."); val creating = id == "new"
        requirePermission(if (creating) "libraries:create" else "libraries:update")
        val paths = d.text("paths").lines().map { it.trim() }.filter { it.isNotEmpty() }
        if (d.text("name").isBlank() || paths.isEmpty()) throw AdminFailure(null, "Enter a name and at least one folder.")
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
        if (actual.name != d.text("name") || actual.paths != paths || actual.enabled != d.flag("enabled") || actual.auto_scan != d.flag("auto_scan") || actual.watch_for_changes != d.flag("watch_for_changes") || actual.analyze_on_scan != d.flag("analyze_on_scan") || actual.scan_interval_minutes != number("scan_interval_minutes") || actual.max_retry_attempts != number("max_retry_attempts") || actual.movie_ref_batch_size != number("movie_ref_batch_size")) throw AdminFailure(null, "The saved configuration differs from this draft. Your draft is retained.")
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
    private suspend fun loadScans(page: String? = null, generation: Long = routeGeneration) {
        val active = transport.read<AdminScans>(identity, "/scan/active").scans
        val history = transport.request(identity, "/scan/history?limit=100").objectValue()["history"] ?: JsonArray(emptyList())
        if (page != null) checkRoute(page, generation)
        scans = (active + json.decodeFromJsonElement<List<AdminScan>>(history)).distinctBy { it.scan_id }
    }
    fun startScan() = execute {
        requirePermission("libraries:scan"); val id = targetId; val key = "scan-intent:$id"
        val correlation = draft(key).text("correlation_id").ifBlank { UUID.randomUUID().toString().also { putDraft(key, AdminDraft(mapOf("correlation_id" to it))) } }
        loadScans()
        fun knownScan() = scans.firstOrNull {
            it.library_id == id && (it.correlation_id == correlation ||
                it.scan_id == correlation || it.scan_id == draft(key).text("scan_id"))
        }
        val known = knownScan()
        if (known != null) { notice = "Scan ${known.status}."; return@execute }
        if (draft(key).flag("dispatched")) {
            throw AdminFailure(null, "This scan request has not been confirmed. Review the scan history before preparing a separate scan; checking again will not start another scan.")
        }
        // Persist dispatch before IO. A lost acknowledgement may have reused a
        // different active run, so the same correlation alone is not safe to replay.
        putDraft(key, draft(key).with("dispatched", "true"))
        val write = runCatching { transport.request(identity, "/libraries/$id/scans:start", "POST", payload("correlation_id" to correlation)) }
        val accepted = write.getOrNull()?.let { json.decodeFromJsonElement<AdminScanAccepted>(it) }
        if (accepted != null) putDraft(key, draft(key).with("scan_id", accepted.scan_id))
        loadScans()
        knownScan()?.let { notice = "Scan ${it.status}."; return@execute }
        if (accepted == null) { write.getOrThrow(); return@execute }
        notice = "Scan ${accepted.status}${if (accepted.disposition == "reused") " (already requested)" else ""}. Refresh for progress."
    }
    fun newScanIntent() { forget("scan-intent:$targetId"); notice = "Ready to start a new scan." }
    fun scanCommand(scan: AdminScan, command: String) = execute {
        requirePermission("libraries:scan")
        val write = runCatching { transport.request(identity, "/libraries/${scan.library_id}/scans:$command", "POST", payload("scan_id" to scan.scan_id)) }
        loadScans(); write.getOrThrow(); notice = "${command.replaceFirstChar { it.uppercase() }} requested. Refresh to check progress."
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
        checkAdmin(); val original = security ?: throw AdminFailure(null, "Reload security settings first."); val d = draft("security")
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
