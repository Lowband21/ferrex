package com.ferrex.android.core.api

import kotlinx.serialization.SerializationException
import com.ferrex.presentation.core.ConnectionFailure
import com.ferrex.presentation.core.ConnectionResult
import okhttp3.Authenticator
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.Route
import java.io.IOException

/**
 * The OkHttp 401 hook: a single-flight token refresh that replays the refused request with the new
 * token. A 401 on the current token is reported to the connection lifecycle (D6), which owns what a
 * refresh outcome means; the lifecycle's own `Refresh` joins the refresh under way here ([refresh]).
 */
class TokenRefreshAuthenticator(
    private val serverConfig: ServerConfig,
    private val authInterceptor: AuthInterceptor,
    private val refreshClient: OkHttpClient = OkHttpClient.Builder().ferrexTransport().build(),
) : Authenticator {
    @Volatile
    var refreshTokenProvider: (() -> String?)? = null

    @Volatile
    var onTokenRefreshed: ((AuthTokens, Long) -> Boolean)? = null

    /** A 401 answered the current token on a request sent under this lifecycle epoch, with this credential revision. */
    @Volatile
    var onUnauthorized: ((epoch: Long, revision: Long) -> Unit)? = null

    private val refreshHttpClient = refreshClient.newBuilder().followRedirects(false).followSslRedirects(false).build()
    private val lock = Any()
    private val json = FerrexApiClient.DefaultJson

    override fun authenticate(route: Route?, response: Response): Request? {
        // A provider artwork failure cannot refresh or receive Ferrex credentials.
        if (ServerConfig.isDirect(serverConfig.serverUrl)) {
            val selected = runCatching { serverConfig.requireUrl() }.getOrNull() ?: return null
            if (!response.request.url.toString().startsWith("$selected/")) return null
        }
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
        // Refused again after a replay: the lifecycle checks the session rather than refreshing again.
        if (response.request.header(RETRY_HEADER) != null) return report(response).let { null }

        retryWithCurrentTokenIfRotated(response, expectedEpoch)?.let { return it }

        val refreshToken = refreshTokenProvider?.invoke()
        if (refreshToken.isNullOrBlank()) return report(response).let { null }

        synchronized(lock) {
            if (expectedEpoch != authInterceptor.sessionEpoch) return null
            retryWithCurrentTokenIfRotated(response, expectedEpoch)?.let { return it }
            // Reported while this single flight is held: the lifecycle's Refresh joins it (C2).
            report(response)
            val epoch = expectedEpoch
            val refreshedTokens = requestRefresh(refreshToken, epoch, response.request.tag(AuthRequestBinding::class.java)).tokens ?: return null
            if (!publish(refreshedTokens, epoch)) return null
            return response.request.newBuilder()
                .header("Authorization", "Bearer ${refreshedTokens.accessToken}")
                .header(RETRY_HEADER, "true")
                .build()
        }
    }

    /**
     * The connection lifecycle's `Refresh` (D6): joins a refresh under way, and answers `Refreshed` with
     * no request when a token was published since credential revision [since] (C2). The lifecycle
     * classifies a failure; a missing refresh token is a 401.
     */
    fun refresh(since: Long?): ConnectionResult = synchronized(lock) {
        if (since != null && authInterceptor.credentialRevision.value > since) return ConnectionResult.Refreshed
        val token = refreshTokenProvider?.invoke()?.takeIf { it.isNotBlank() }
            ?: return ConnectionResult.Failed(ConnectionFailure.Http(401.toUShort()))
        val epoch = authInterceptor.sessionEpoch
        val outcome = requestRefresh(token, epoch, null)
        val tokens = outcome.tokens ?: return ConnectionResult.Failed(outcome.failure ?: ConnectionFailure.Invalid)
        if (publish(tokens, epoch)) ConnectionResult.Refreshed else ConnectionResult.Failed(ConnectionFailure.Invalid)
    }

    /** Only a 401 on the credential still current is reported, with its revision (C2). */
    private fun report(response: Response) {
        val sent = response.request.tag(ConnectionRequestEpoch::class.java)?.takeUnless { it.lifecycle } ?: return
        val revision = synchronized(authInterceptor) {
            authInterceptor.credentialRevision.value.takeIf {
                response.request.header("Authorization") == "Bearer ${authInterceptor.accessToken}"
            }
        } ?: return
        onUnauthorized?.invoke(sent.value, revision)
    }

    /** The callback waits for the IO durability worker without holding the publication monitor. */
    private fun publish(tokens: AuthTokens, epoch: Long): Boolean = epoch == authInterceptor.sessionEpoch &&
        onTokenRefreshed?.invoke(tokens, epoch) == true && authInterceptor.setRefreshedAccessToken(tokens.accessToken, epoch)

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

    private class Outcome(val tokens: AuthTokens? = null, val failure: ConnectionFailure? = null)

    private fun requestRefresh(refreshToken: String, expectedEpoch: Long, binding: AuthRequestBinding?): Outcome {
        val refreshRequest = synchronized(authInterceptor) {
            if (expectedEpoch != authInterceptor.sessionEpoch) return Outcome()
            if (binding != null && !authInterceptor.isCurrent(binding)) return Outcome()
            val baseUrl = binding?.baseUrl ?: serverConfig.requireUrl()
            if (baseUrl.isBlank()) return Outcome(failure = ConnectionFailure.Invalid)
            val requestBody = json.encodeToString(RefreshRequest.serializer(), RefreshRequest(refreshToken))
                .toRequestBody(JSON_MEDIA_TYPE)
            Request.Builder()
                .url("${ServerConfig.normalize(baseUrl)}${FerrexApiClient.Routes.REFRESH}")
                .header("Accept", JSON_MEDIA_TYPE.toString())
                .post(requestBody).build()
        }
        val invalid = Outcome(failure = ConnectionFailure.Invalid)
        return try {
            refreshHttpClient.newCall(refreshRequest).execute().use { refreshResponse ->
                if (!refreshResponse.isSuccessful) return Outcome(failure = ConnectionFailure.Http(refreshResponse.code.toUShort()))
                val body = refreshResponse.body?.string()
                if (body.isNullOrBlank()) return invalid
                val envelope = json.decodeFromString(ApiEnvelope.serializer(AuthTokens.serializer()), body)
                val tokens = envelope.data
                if (envelope.status != null && envelope.status != "success") return Outcome(failure = ConnectionFailure.Http(401.toUShort()))
                if (tokens == null || tokens.accessToken.isBlank() || tokens.refreshToken.isBlank()) invalid else Outcome(tokens)
            }
        } catch (e: IOException) {
            Outcome(failure = ConnectionFailure.Network)
        } catch (e: SerializationException) {
            invalid
        } catch (e: IllegalArgumentException) {
            Outcome(failure = ConnectionFailure.Network)
        }
    }

    companion object {
        const val RETRY_HEADER = "X-Ferrex-Retry-With-Refresh"
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}
