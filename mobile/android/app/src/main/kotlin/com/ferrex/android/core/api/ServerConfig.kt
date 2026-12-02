package com.ferrex.android.core.api

import com.ferrex.connectivity.DirectConnection
import com.ferrex.connectivity.DirectConnectionStatus
import com.ferrex.connectivity.connectionIdentity
import com.ferrex.connectivity.connectionProfile
import java.util.concurrent.ConcurrentHashMap

/** Owns one selected public profile and its revocable, process-local route. */
class ServerConfig : AutoCloseable {
    @Volatile
    var serverUrl: String = ""
        private set

    val isConfigured: Boolean get() = serverUrl.isNotBlank()
    val identity: String get() = identity(serverUrl)
    val hasRoute: Boolean get() = !isDirect(serverUrl) || direct != null
    @Volatile private var direct: ActiveRoute? = null

    @Synchronized
    fun setUrl(url: String) {
        val profile = normalize(url)
        if (profile == serverUrl && (direct != null || !isDirect(profile))) return
        // Construct before replacing a working selection. This binds local
        // sockets only; the peer handshake runs before the first HTTP request.
        val next = if (isDirect(profile)) {
            val info = connectionProfile(profile)
            // Binding failure is a recoverable unavailable route. It must never
            // keep an old credential-bearing socket alive or prevent a logout.
            runCatching { ActiveRoute(info.savedEndpoint, DirectConnection(info.savedEndpoint)) }.getOrNull()
        } else null
        retireDirect()
        serverUrl = profile
        direct = next
        if (next != null) routes[identity] = next
    }

    @Synchronized
    fun clear() {
        retireDirect()
        serverUrl = ""
    }

    /** Call after invalidating credentials. Captured URLs can never follow a new login. */
    @Synchronized
    fun restartDirect() {
        if (!isDirect(serverUrl)) return
        val profile = serverUrl
        retireDirect()
        setUrl(profile)
    }

    @Synchronized
    fun stopDirect() = retireDirect()

    private fun retireDirect() {
        val old = direct ?: return
        routes.remove(identity(old.profile), old)
        direct = null
        old.handle.stop()
        old.handle.destroy()
    }

    override fun close() = clear()

    fun requireUrl(): String {
        check(serverUrl.isNotBlank()) { "Server URL is not configured" }
        return transportUrl(identity)
    }

    companion object {
        // Native shells select one server. Entries only exist while an owning
        // ServerConfig holds the handle; a logical pin can never initiate a dial.
        private class ActiveRoute(val profile: String, val handle: DirectConnection)
        private val routes = ConcurrentHashMap<String, ActiveRoute>()

        fun isDirect(value: String): Boolean = value.startsWith("ferrex://connect/") || value.startsWith("ferrex://server/")

        fun identity(value: String): String = when {
            value.isBlank() -> ""
            isDirect(value.trim()) -> connectionIdentity(value.trim())
            else -> normalize(value)
        }

        /** Resolve before capturing a request. Never store this return value. */
        fun transportUrl(value: String): String {
            if (!isDirect(value)) return normalize(value)
            val active = routes[identity(value)] ?: throw java.io.IOException("The direct connection is closed")
            try {
                if (active.handle.status() != DirectConnectionStatus.CLOSED) return active.handle.baseUrl()
            } catch (_: Exception) { /* Concurrent retirement is an unavailable route. */ }
            throw java.io.IOException("The direct connection is closed")
        }

        /** Why a direct route failed, when the transport knows; null otherwise. */
        fun directProblem(value: String): String? {
            if (!isDirect(value)) return null
            val status = try { routes[identity(value)]?.handle?.status() } catch (_: Exception) { null }
            return if (status == DirectConnectionStatus.NO_DIRECT_ROUTE) NO_DIRECT_ROUTE else null
        }

        const val NO_DIRECT_ROUTE =
            "No direct route to the server from this network. Try another network, or ask the server owner about a port forward."

        fun expectedServerId(value: String): String? = identity(value)
            .takeIf { it.startsWith("ferrex://server/") }?.removePrefix("ferrex://server/")?.substringBefore('/')

        fun label(value: String): String = expectedServerId(value)?.let { "Direct server $it" } ?: value

        fun publicProfile(value: String): String = if (value.startsWith("ferrex://server/")) {
            routes[identity(value)]?.profile.orEmpty()
        } else value

        /** Trimmed, without a trailing slash, and with `http://` added when no scheme was typed (as `localhost:3000`). */
        fun normalize(url: String): String {
            val trimmed = url.trim().trimEnd('/')
            if (trimmed.startsWith("ferrex://connect/")) return connectionProfile(trimmed).savedEndpoint
            if (trimmed.startsWith("ferrex://server/")) return connectionIdentity(trimmed)
            return if (trimmed.isEmpty() || trimmed.contains("://")) trimmed else "http://$trimmed"
        }
    }
}
