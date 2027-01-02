package com.ferrex.android.core.api

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import okhttp3.Interceptor
import okhttp3.Response

class AuthInterceptor : Interceptor {
    @Volatile
    var accessToken: String? = null
        private set

    private val _credentialRevision = MutableStateFlow(0L)
    val credentialRevision: StateFlow<Long> = _credentialRevision.asStateFlow()

    private fun replaceCredential() {
        _credentialRevision.value += 1

    }

    private val epoch = java.util.concurrent.atomic.AtomicLong()
    val sessionEpoch: Long get() = epoch.get()

    private var generation = 0L
    private var origin = ""
    private var route = ""

    @Synchronized
    fun beginAuthOperation(baseUrl: String): Long {
        generation++
        epoch.incrementAndGet()
        origin = ServerConfig.identity(baseUrl)
        route = runCatching { ServerConfig.transportUrl(baseUrl) }.getOrDefault("")
        return generation
    }

    @Synchronized
    fun bindAuthRequest(baseUrl: String): AuthRequestBinding {
        check(ServerConfig.identity(baseUrl) == origin) { "Auth origin changed" }
        check(route.isNotBlank()) { "Connection is unavailable" }
        return AuthRequestBinding(route, generation, sessionEpoch, accessToken, revision = _credentialRevision.value,
            connectionEpoch = connectionEpoch, identity = origin)
    }

    @Synchronized
    fun isCurrent(binding: AuthRequestBinding): Boolean =
        binding.generation == generation && binding.epoch == sessionEpoch && binding.identity == origin && binding.baseUrl == route

    /** [binding]'s bearer is still the one sent: a refresh replaces it under the same epoch. */
    @Synchronized
    fun isCredentialCurrent(binding: AuthRequestBinding): Boolean = isCurrent(binding) && binding.revision == _credentialRevision.value

    @Synchronized
    internal fun contentAccessCredential() = ContentAccessCredential(accessToken, sessionEpoch, _credentialRevision.value)

    @Synchronized
    fun setAccessToken(token: String?) {
        val next = token?.takeIf { it.isNotBlank() }
        if (next != accessToken) {
            epoch.incrementAndGet()
            replaceCredential()
        }
        accessToken = next
    }

    @Synchronized
    fun setRefreshedAccessToken(token: String, expectedEpoch: Long): Boolean {
        if (sessionEpoch != expectedEpoch || accessToken == null) return false
        if (accessToken != token) {
            replaceCredential()
            accessToken = token
        }
        return true
    }

    @Synchronized
    fun clearAccessToken() {
        epoch.incrementAndGet()
        replaceCredential()
        accessToken = null
    }

    /** The connection lifecycle's epoch (D6), stamped on each request it does not send itself. */
    @Volatile
    var connectionEpoch: Long = 0

    /** A request outside the lifecycle, sent under this lifecycle epoch, got no answer. */
    @Volatile
    var onUnreachable: ((Long) -> Unit)? = null

    /** A request outside the lifecycle that sent this credential was refused with this status (401 or 403). */
    @Volatile
    var onRefused: ((AuthRequestBinding, Int) -> Unit)? = null

    /** A request that sent [credential] on its own client was answered with [status]; a refusal is reported (D6). */
    fun answered(credential: AuthRequestBinding, status: Int) {
        if (status == 401 || status == 403) onRefused?.invoke(credential, status)
    }

    /** A request that sent [credential] on its own client got no answer from the server (D6). */
    fun unanswered(credential: AuthRequestBinding) { onUnreachable?.invoke(credential.connectionEpoch) }

    override fun intercept(chain: Interceptor.Chain): Response {
        val sent = connectionEpoch
        val request = chain.request().let {
            if (it.tag(ConnectionRequestEpoch::class.java) != null) it
            else it.newBuilder().tag(ConnectionRequestEpoch::class.java, ConnectionRequestEpoch(sent)).build()
        }
        val binding = request.tag(AuthRequestBinding::class.java)
        if (binding != null) {
            if (!isCurrent(binding) || !request.url.toString().startsWith(binding.baseUrl.trimEnd('/') + "/")) {
                throw java.io.IOException("Auth request is no longer current")
            }
            // Bound requests already carry their captured bearer (or deliberately no bearer).
            return proceed(chain, request, sent)
        }
        // External provider artwork remains external; a Ferrex credential is
        // only attached to this direct profile's owned local route.
        val directRoute = synchronized(this) { route.takeIf { ServerConfig.isDirect(origin) } }
        if (directRoute != null && !request.url.toString().startsWith("$directRoute/"))
            return proceed(chain, request, sent)
        if (shouldSkip(request.url.encodedPath)) return proceed(chain, request, sent)
        val captured = synchronized(this) { accessToken to sessionEpoch }
        val token = captured.first
        if (token == null && request.header("Authorization") == null) return proceed(chain, request, sent)
        val builder = request.newBuilder().tag(AuthRequestEpoch::class.java, AuthRequestEpoch(captured.second))
        if (request.header("Authorization") != null) return proceed(chain, builder.build(), sent)
        val authenticatedRequest = builder
            .header("Authorization", "Bearer $token")
            .build()
        return proceed(chain, authenticatedRequest, sent)
    }

    private fun proceed(chain: Interceptor.Chain, request: okhttp3.Request, epoch: Long): Response {
        fun unreachable() {
            if (!chain.call().isCanceled() && request.tag(ConnectionRequestEpoch::class.java)?.lifecycle != true &&
                request.tag(NoReachabilityEvidence::class.java) == null) onUnreachable?.invoke(epoch)
        }
        val response = try { chain.proceed(request) } catch (e: java.io.IOException) {
            if (e !is RequestFenced) unreachable()
            throw e
        }
        if (response.unanswered) unreachable()
        return response
    }

    private fun shouldSkip(path: String): Boolean = PUBLIC_PATH_SUFFIXES.any { path.endsWith(it) }

    companion object {
        private val PUBLIC_PATH_SUFFIXES = setOf(
            "/api/v1/setup/status",
            "/api/v1/auth/device/login",
            "/api/v1/auth/device/users",
            "/api/v1/auth/device/pin/challenge",
            "/api/v1/auth/device/pin",
            "/api/v1/auth/refresh",
        )
    }
}

internal data class AuthRequestEpoch(val value: Long)

/**
 * Something in front of the server answered for it: a proxy, or this device's own end of a direct connection. The
 * server uses these statuses too, for troubles of its own, and signs each answer with the run that gave it.
 */
internal val Response.unanswered: Boolean get() = code in 502..504 && header("X-Ferrex-Boot") == null

/**
 * Tags a request whose failure says nothing about the server's reachability (D6): image bytes and
 * manifests (a broken image is not an outage) and a stream's handshake (streams end on their own).
 */
object NoReachabilityEvidence {
    fun tag(request: okhttp3.Request.Builder) = request.tag(NoReachabilityEvidence::class.java, this)
}

/** A request its own authority fence stopped before it was sent: no evidence about reachability. */
class RequestFenced(message: String) : java.io.IOException(message)

/** The lifecycle epoch a request was sent under; the lifecycle's own requests set [lifecycle]. */
data class ConnectionRequestEpoch(val value: Long, val lifecycle: Boolean = false)

internal data class ContentAccessCredential(val bearer: String?, val epoch: Long, val revision: Long) {
    override fun toString() = "ContentAccessCredential(redacted)"
}
