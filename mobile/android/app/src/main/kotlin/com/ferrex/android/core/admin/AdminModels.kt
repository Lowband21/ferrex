package com.ferrex.android.core.admin

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

@Serializable data class AdminIdentity(val origin: String, val userId: String, val sessionKey: String)
@Serializable data class AdminUser(val id: String, val username: String, val display_name: String = "", val email: String? = null, val avatar_url: String? = null, val is_active: Boolean = true, val roles: List<String> = emptyList(), val session_count: Int = 0)
@Serializable data class AdminUserPage(val users: List<AdminUser>, val total: Int, val offset: Int = 0, val limit: Int = 1000)
@Serializable data class AdminRole(val id: String, val name: String, val description: String? = null, val permissions: List<String> = emptyList()) {
    val admin: Boolean get() = name == "admin"
}
@Serializable data class AdminRoles(val roles: List<AdminRole>)
@Serializable data class AdminPermission(val name: String, val category: String, val description: String? = null)
/** One permission of a list is enough for that part. */
internal object AdminRights {
    val LIBRARIES = listOf("libraries:create", "libraries:update", "libraries:delete", "libraries:scan")
    val FOLDERS = listOf("libraries:create", "libraries:update")
    /** How the server is, and its jobs. */
    val WORK = listOf("server:read_settings", "server:manage_tasks")
    val VIEWERS = listOf("server:read_settings")
    val SERVER = LIBRARIES + WORK
}
/** What an account may do. The server goes by the same rules, so these pages offer nothing that it refuses. */
@Serializable data class AdminPermissions(val user_id: String, val roles: List<AdminRole> = emptyList(), val permissions: Map<String, Boolean> = emptyMap()) {
    /** Administrators may do everything, whatever is decided for them alone. */
    val admin: Boolean get() = roles.any { it.admin }
    fun has(name: String) = admin || permissions[name] == true

    /** One of [names] is enough. Where there is none, only administrators get through. */
    fun hasAny(names: List<String>) = admin || names.any(::has)

    /** Only administrators change, sign out or delete an administrator. */
    fun mayTouch(account: AdminPermissions) = admin || !account.admin

    /** Whether they may give [role] to an account, or take it away. There is no [account] before it is created. */
    fun mayTurn(role: AdminRole, account: AdminPermissions?): Boolean = when {
        account != null && !mayTouch(account) -> false
        // Nobody takes a role from themselves.
        account != null && account.roles.any { it.id == role.id } -> account.user_id != user_id
        // Whoever may create accounts may create ordinary ones.
        account == null && role.name == "user" -> true
        // Nobody gives a right that they do not have.
        else -> admin || !role.admin && role.permissions.all { has(it) || account?.has(it) == true }
    }
}
@Serializable data class AdminContentAccess(val account_id: String, val all_libraries: Boolean, val library_ids: List<String>, val revision: Long)
@Serializable data class AdminSession(val id: String, val user_id: String, val device_name: String? = null, val ip_address: String? = null, val last_active: Long = 0)
@Serializable data class AdminDevice(val id: String, val name: String, val status: String, val pin_configured: Boolean = false, val trusted_until: String? = null, val last_seen_at: String = "", val platform: String? = null, val last_activity: String? = null)
@Serializable data class AdminTrustedDevice(val device_id: String, val device_name: String, val platform: String, val is_current: Boolean = false)
@Serializable data class AdminLibrary(val id: String, val name: String, val library_type: String, val paths: List<String>, val scan_interval_minutes: Int = 60, val enabled: Boolean = true, val auto_scan: Boolean = true, val watch_for_changes: Boolean = true, val analyze_on_scan: Boolean = false, val max_retry_attempts: Int = 3, val movie_ref_batch_size: Int = 250, val last_scan: String? = null)
@Serializable data class AdminScan(val scan_id: String, val library_id: String, val correlation_id: String? = null, val status: String = "", val phase: String? = null, val sequence: Long = 0, val completed_items: Long = 0, val total_items: Long = 0, val failed_items: Long = 0, val needs_attention_items: Long = 0, val started_at: String = "")
@Serializable data class AdminScans(val scans: List<AdminScan> = emptyList())
@Serializable data class AdminScanAccepted(val scan_id: String, val correlation_id: String, val status: String = "pending", val disposition: String = "created")
@Serializable data class AdminRootEntry(val name: String, val relative_path: String, val kind: String)
@Serializable data class AdminRootBrowser(val media_root: String, val current_path: String, val parent_path: String? = null, val display_path: String, val entries: List<AdminRootEntry>)

/** Deliberately excludes credentials. Safe for Android saved state. */
@Serializable data class AdminDraft(val values: Map<String, String> = emptyMap(), val selected: Set<String> = emptySet(), val revision: Long = 0) {
    fun text(key: String) = values[key].orEmpty()
    fun flag(key: String) = text(key) == "true"
    fun with(key: String, value: String) = copy(values = values + (key to value))
}

class AdminFailure(val status: Int?, override val message: String, val uncertain: Boolean = false) : Exception(message)

internal fun JsonElement.objectValue() = this as? JsonObject ?: throw AdminFailure(null, "The server returned an unreadable response.")
internal fun JsonObject.text(key: String) = (get(key) as? JsonPrimitive)?.contentOrNull.orEmpty()
internal fun payload(vararg values: Pair<String, Any?>): JsonObject = buildJsonObject {
    values.forEach { (key, value) -> when (value) {
        null -> Unit
        is Boolean -> put(key, value)
        is Number -> put(key, value)
        is JsonElement -> put(key, value)
        is Iterable<*> -> put(key, JsonArray(value.map { JsonPrimitive(it.toString()) }))
        else -> put(key, value.toString())
    } }
}
