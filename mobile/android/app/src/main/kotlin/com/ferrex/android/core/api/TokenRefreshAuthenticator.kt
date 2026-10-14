package com.ferrex.android.core.api

import kotlinx.serialization.SerializationException
import okhttp3.Authenticator
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.Route
import java.io.IOException

class TokenRefreshAuthenticator(
    private val serverConfig: ServerConfig,
    private val authInterceptor: AuthInterceptor,
    private val refreshClient: OkHttpClient = OkHttpClient.Builder().build(),
) : Authenticator {
    @Volatile
    var refreshTokenProvider: (() -> String?)? = null

    @Volatile
    var onTokenRefreshed: ((AuthTokens, Long) -> Boolean)? = null

    @Volatile
    var onSessionInvalidated: ((RefreshInvalidationReason) -> Unit)? = null

    @Volatile
    var onRefreshTemporarilyUnavailable: (() -> Unit)? = null

    private val refreshHttpClient = refreshClient.newBuilder().followRedirects(false).followSslRedirects(false).build()
    private val lock = Any()
    private val json = FerrexApiClient.DefaultJson

    override fun authenticate(route: Route?, response: Response): Request? {
        if (response.request.tag(AuthRequestBinding::class.java)?.refreshAllowed == false) return null
        val expectedEpoch = response.request.tag(AuthRequestEpoch::class.java)?.value ?: authInterceptor.sessionEpoch
        if (expectedEpoch != authInterceptor.sessionEpoch) return null
        val path = response.request.url.encodedPath
        if (path.endsWith(FerrexApiClient.Routes.REFRESH)) {
            return null
        }
        if (path.endsWith(FerrexApiClient.Routes.DEVICE_LOGIN) || path.endsWith(FerrexApiClient.Routes.PIN_LOGIN)) {
            return null
        }
        if (response.request.header(RETRY_HEADER) != null) {
            invalidate(RefreshInvalidationReason.RetriedRequestRejected, expectedEpoch)
            return null
        }

        retryWithCurrentTokenIfRotated(response, expectedEpoch)?.let { return it }

        val refreshToken = refreshTokenProvider?.invoke()
        if (refreshToken.isNullOrBlank()) {
            invalidate(RefreshInvalidationReason.MissingRefreshToken, expectedEpoch)
            return null
        }

        synchronized(lock) {
            if (expectedEpoch != authInterceptor.sessionEpoch) return null
            retryWithCurrentTokenIfRotated(response, expectedEpoch)?.let { return it }

            val epoch = expectedEpoch
            val refreshedTokens = requestRefresh(refreshToken, epoch, response.request.tag(AuthRequestBinding::class.java)) ?: return null
            if (epoch != authInterceptor.sessionEpoch) return null
            // The callback waits for the IO durability worker without holding the publication monitor.
            if (onTokenRefreshed?.invoke(refreshedTokens, epoch) != true) return null
            if (!authInterceptor.setRefreshedAccessToken(refreshedTokens.accessToken, epoch)) return null
            return response.request.newBuilder()
                .header("Authorization", "Bearer ${refreshedTokens.accessToken}")
                .header(RETRY_HEADER, "true")
                .build()
        }
    }

    private fun retryWithCurrentTokenIfRotated(response: Response, expectedEpoch: Long): Request? = synchronized(authInterceptor) {
        if (expectedEpoch != authInterceptor.sessionEpoch) return@synchronized null
        val requestToken = response.request.header("Authorization")?.removePrefix("Bearer ")
        val currentToken = authInterceptor.accessToken
        if (!currentToken.isNullOrBlank() && requestToken != null && requestToken != currentToken) {
            return response.request.newBuilder()
                .header("Authorization", "Bearer $currentToken")
                .header(RETRY_HEADER, "true")
                .build()
        }
        return null
    }

    private fun requestRefresh(refreshToken: String, expectedEpoch: Long, binding: AuthRequestBinding?): AuthTokens? {
        val refreshRequest = synchronized(authInterceptor) {
            if (expectedEpoch != authInterceptor.sessionEpoch) return null
            if (binding != null && !authInterceptor.isCurrent(binding)) return null
            val baseUrl = binding?.baseUrl ?: serverConfig.serverUrl
            if (baseUrl.isBlank()) {
                invalidate(RefreshInvalidationReason.MissingServerUrl, expectedEpoch)
                return null
            }
            val requestBody = json.encodeToString(RefreshRequest.serializer(), RefreshRequest(refreshToken))
                .toRequestBody(JSON_MEDIA_TYPE)
            Request.Builder()
                .url("${ServerConfig.normalize(baseUrl)}${FerrexApiClient.Routes.REFRESH}")
                .header("Accept", JSON_MEDIA_TYPE.toString())
                .post(requestBody).build()
        }

        return try {
            refreshHttpClient.newCall(refreshRequest).execute().use { refreshResponse ->
                if (!refreshResponse.isSuccessful) {
                    when {
                        refreshResponse.code == 401 || refreshResponse.code == 403 -> {
                            invalidate(RefreshInvalidationReason.RefreshRejected, expectedEpoch)
                        }
                        refreshResponse.code.isTemporaryRefreshFailure() -> markTemporaryRefreshUnavailable(expectedEpoch)
                        else -> invalidate(RefreshInvalidationReason.RefreshRejected, expectedEpoch)
                    }
                    return null
                }

                val body = refreshResponse.body?.string()
                if (body.isNullOrBlank()) {
                    invalidate(RefreshInvalidationReason.InvalidRefreshResponse, expectedEpoch)
                    return null
                }

                val envelope = try {
                    json.decodeFromString(ApiEnvelope.serializer(AuthTokens.serializer()), body)
                } catch (e: SerializationException) {
                    invalidate(RefreshInvalidationReason.InvalidRefreshResponse, expectedEpoch)
                    return null
                } catch (e: IllegalArgumentException) {
                    invalidate(RefreshInvalidationReason.InvalidRefreshResponse, expectedEpoch)
                    return null
                }

                val tokens = envelope.data
                if (envelope.status != null && envelope.status != "success") {
                    invalidate(RefreshInvalidationReason.RefreshRejected, expectedEpoch)
                    return null
                }
                if (tokens == null || tokens.accessToken.isBlank() || tokens.refreshToken.isBlank()) {
                    invalidate(RefreshInvalidationReason.InvalidRefreshResponse, expectedEpoch)
                    return null
                }
                tokens
            }
        } catch (e: IOException) {
            markTemporaryRefreshUnavailable(expectedEpoch)
            null
        } catch (e: IllegalArgumentException) {
            markTemporaryRefreshUnavailable(expectedEpoch)
            null
        }
    }

    private fun markTemporaryRefreshUnavailable(expectedEpoch: Long) = synchronized(authInterceptor) {
        if (expectedEpoch == authInterceptor.sessionEpoch) onRefreshTemporarilyUnavailable?.invoke()
    }

    private fun invalidate(reason: RefreshInvalidationReason, expectedEpoch: Long) = synchronized(authInterceptor) {
        if (expectedEpoch != authInterceptor.sessionEpoch) return@synchronized
        authInterceptor.clearAccessToken()
        onSessionInvalidated?.invoke(reason)
    }

    private fun Int.isTemporaryRefreshFailure(): Boolean = this == 408 || this == 429 || this >= 500

    companion object {
        const val RETRY_HEADER = "X-Ferrex-Retry-With-Refresh"
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}

enum class RefreshInvalidationReason {
    MissingRefreshToken,
    MissingServerUrl,
    RefreshRejected,
    RefreshFailed,
    InvalidRefreshResponse,
    RetriedRequestRejected,
}
