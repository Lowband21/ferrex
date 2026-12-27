package com.ferrex.android.core.api

import com.ferrex.connectivity.DirectConnection
import com.ferrex.connectivity.DirectConnectionStatus
import com.ferrex.connectivity.DirectPathState
import com.ferrex.connectivity.connectionIdentity
import com.ferrex.connectivity.connectionProfile
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest

/** Owns one selected public profile and its revocable, process-local route. */
class ServerConfig : AutoCloseable {
    @Volatile
    var serverUrl: String = ""
        private set

    val isConfigured: Boolean get() = serverUrl.isNotBlank()
    val identity: String get() = identity(serverUrl)
    val hasRoute: Boolean get() = !isDirect(serverUrl) || direct != null
    private val selection = MutableStateFlow<ActiveRoute?>(null)
    private val direct: ActiveRoute? get() = selection.value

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
        if (next != null) routes[identity] = next
        selection.value = next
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

    /** A new default network can change the UDP binding beneath a live bridge. */
    @Synchronized
    fun networkChanged() {
        direct?.handle?.networkChanged()
    }

    /** Check the owning handle again on the receiving host's thread. */
    internal suspend fun observePaths(changed: (path: DirectPathState, current: () -> Boolean) -> Unit) {
        selection.collectLatest { route ->
            if (route == null) return@collectLatest
            var path = DirectPathState(0uL, false, false)
            while (direct === route) {
                path = try {
                    route.handle.pathChanged(path)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: IllegalStateException) {
                    // A concurrent sign-out destroyed this handle.
                    return@collectLatest
                }
                if (path.closed) return@collectLatest
                changed(path) { direct === route }
            }
        }
    }

    /** Join any pending dial before starting the verification RTT. Never
     * resolve a captured credential against a different loopback handle. */
    internal suspend fun prepareVerification(server: String, baseUrl: String): Boolean {
        if (!isDirect(server)) return true
        val route = direct ?: return false
        return try {
            if (identity(route.profile) != identity(server) || route.baseUrl != baseUrl) return false
            route.handle.connect()
            direct === route
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            false
        }
    }

    private fun retireDirect() {
        val old = direct ?: return
        routes.remove(identity(old.profile), old)
        selection.value = null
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
        private class ActiveRoute(val profile: String, val handle: DirectConnection) {
            val baseUrl: String = handle.baseUrl()
        }
        private val routes = ConcurrentHashMap<String, ActiveRoute>()

        // The Rust parse of a direct link depends only on its text, but every call crosses JNA,
        // which is slow on Android, and hot paths (each playback event, the remote loop) ask about
        // the same link many times a second. Successful answers are remembered; failures are not.
        private const val PARSED_LIMIT = 256
        private val identities = ConcurrentHashMap<String, String>()
        private val savedEndpoints = ConcurrentHashMap<String, String>()

        private fun ConcurrentHashMap<String, String>.parsed(text: String, parse: (String) -> String): String =
            get(text) ?: parse(text).also { if (size >= PARSED_LIMIT) clear(); put(text, it) }

        private fun linkIdentity(text: String) = identities.parsed(text, ::connectionIdentity)

        private fun linkSavedEndpoint(text: String) = savedEndpoints.parsed(text) { connectionProfile(it).savedEndpoint }

        fun isDirect(value: String): Boolean = value.startsWith("ferrex://connect/") || value.startsWith("ferrex://server/")

        fun identity(value: String): String = when {
            value.isBlank() -> ""
            isDirect(value.trim()) -> linkIdentity(value.trim())
            else -> normalize(value)
        }

        /** Resolve before capturing a request. Never store this return value. */
        fun transportUrl(value: String): String {
            if (!isDirect(value)) return normalize(value)
            val active = routes[identity(value)] ?: throw java.io.IOException("The direct connection is closed")
            try {
                if (active.handle.status() != DirectConnectionStatus.CLOSED) return active.baseUrl
            } catch (_: Exception) { /* Concurrent retirement is an unavailable route. */ }
            throw java.io.IOException("The direct connection is closed")
        }

        /** A peer HTTP response, including a refused redirect, lacks this
         * local marker. Plain server URLs never supply transport evidence. */
        internal fun transportFailure(baseUrl: String, response: okhttp3.Response): Boolean =
            response.code == 502 && response.header("X-Ferrex-Direct-Unavailable") == "1" &&
                routes.values.any { it.baseUrl == baseUrl }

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
            if (trimmed.startsWith("ferrex://connect/")) return linkSavedEndpoint(trimmed)
            if (trimmed.startsWith("ferrex://server/")) return linkIdentity(trimmed)
            return if (trimmed.isEmpty() || trimmed.contains("://")) trimmed else "http://$trimmed"
        }
    }
}
