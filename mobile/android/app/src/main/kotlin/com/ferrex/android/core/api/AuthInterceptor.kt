package com.ferrex.android.core.api

import com.ferrex.android.core.contentaccess.ContentAccessAuthority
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

    @Synchronized
    fun beginAuthOperation(baseUrl: String): Long {
        generation++
        epoch.incrementAndGet()
        origin = ServerConfig.normalize(baseUrl)
        return generation
    }

    @Synchronized
    fun bindAuthRequest(baseUrl: String): AuthRequestBinding {
        check(ServerConfig.normalize(baseUrl) == origin) { "Auth origin changed" }
        return AuthRequestBinding(origin, generation, sessionEpoch, accessToken)
    }

    @Synchronized
    fun isCurrent(binding: AuthRequestBinding): Boolean =
        binding.generation == generation && binding.epoch == sessionEpoch && binding.baseUrl == origin

    @Synchronized
    internal fun contentAccessCredential() = ContentAccessCredential(accessToken, sessionEpoch, _credentialRevision.value)

    @Synchronized
    fun setAccessToken(token: String?) {
        val next = token?.takeIf { it.isNotBlank() }
        if (next != accessToken) {
            epoch.incrementAndGet()
            ContentAccessAuthority.revoke()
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
        ContentAccessAuthority.revoke()
        replaceCredential()
        accessToken = null
    }

    override fun intercept(chain: Interceptor.Chain): Response {
        val request = chain.request()
        val binding = request.tag(AuthRequestBinding::class.java)
        if (binding != null) {
            if (!isCurrent(binding) || !request.url.toString().startsWith(binding.baseUrl.trimEnd('/') + "/")) {
                throw java.io.IOException("Auth request is no longer current")
            }
            // Bound requests already carry their captured bearer (or deliberately no bearer).
            return chain.proceed(request)
        }
        if (shouldSkip(request.url.encodedPath)) return chain.proceed(request)
        val captured = synchronized(this) { accessToken to sessionEpoch }
        val token = captured.first
        if (token == null && request.header("Authorization") == null) return chain.proceed(request)
        val builder = request.newBuilder().tag(AuthRequestEpoch::class.java, AuthRequestEpoch(captured.second))
        if (request.header("Authorization") != null) return chain.proceed(builder.build())
        val authenticatedRequest = builder
            .header("Authorization", "Bearer $token")
            .build()
        return chain.proceed(authenticatedRequest)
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

internal data class ContentAccessCredential(val bearer: String?, val epoch: Long, val revision: Long) {
    override fun toString() = "ContentAccessCredential(redacted)"
}
