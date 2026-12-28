package com.ferrex.android.core.admin

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.api.AuthRequestBinding
import com.ferrex.android.core.api.AuthRequestEpoch
import com.ferrex.android.core.api.FerrexApiClient
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import okhttp3.Authenticator
import okhttp3.CookieJar
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.util.concurrent.TimeUnit

/** Uses the existing credential authority; never follows redirects or replays a write. */
class AdminTransport(
    http: OkHttpClient,
    private val interceptor: AuthInterceptor,
    private val deviceSessionId: (AdminIdentity) -> String? = { null },
    private val identity: () -> AdminIdentity?,
) {
    companion object {
        // Admin lists are paged. Bound decoded bytes too, including chunked/gzip bodies.
        internal const val MAX_RESPONSE_BYTES = 8L * 1024 * 1024
    }
    private val client = http.newBuilder().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).retryOnConnectionFailure(false)
        .callTimeout(30, TimeUnit.SECONDS).build()
    /** A read may go on to the server's next address. A write may have arrived, and is sent once. */
    private val reader = client.newBuilder().retryOnConnectionFailure(true).build()
    private val visitor by lazy {
        reader.newBuilder().apply { interceptors().clear(); networkInterceptors().clear() }
            .cookieJar(CookieJar.NO_COOKIES).callTimeout(10, TimeUnit.SECONDS).build()
    }
    val json = FerrexApiClient.DefaultJson
    fun isCurrent(expected: AdminIdentity) = identity() == expected

    /** The existing auth owner supplies this registered-device ID, never a row or remembered-trust guess. */
    internal fun currentDeviceSessionId(expected: AdminIdentity): String? {
        if (!isCurrent(expected)) return null
        val id = deviceSessionId(expected)?.takeIf { it.isNotBlank() }
        return id.takeIf { isCurrent(expected) }
    }

    suspend fun request(expected: AdminIdentity, path: String, method: String = "GET", body: JsonElement? = null): JsonElement {
        if (!isCurrent(expected)) throw AdminFailure(null, "This account has changed. Reopen Account.")
        val binding = synchronized(interceptor) { interceptor.bindAuthRequest(expected.origin) }
        if (binding.bearer == null) throw AdminFailure(401, "Sign in again to continue.")
        val request = Request.Builder().url(binding.baseUrl.trimEnd('/') + "/api/v1" + path)
            .tag(AuthRequestBinding::class.java, binding).tag(AuthRequestEpoch::class.java, AuthRequestEpoch(binding.epoch))
            .header("Authorization", "Bearer ${binding.bearer}").header("Accept", "application/json")
            .method(method, if (method in setOf("GET", "DELETE")) null else (body ?: JsonObject(emptyMap())).toString().toRequestBody("application/json".toMediaType())).build()
        return withContext(Dispatchers.IO) {
            try {
                (if (method == "GET") reader else client).newCall(request).execute().use { response ->
                    val body = response.body
                    if (body != null && (body.contentLength() > MAX_RESPONSE_BYTES || body.source().request(MAX_RESPONSE_BYTES + 1))) {
                        throw AdminFailure(response.code, if (method == "GET")
                            "This response is too large to display. Try a smaller selection or refresh the list."
                        else "The server response is too large to display. The result is uncertain. Refresh to check what was saved before trying again.", method != "GET")
                    }
                    // The bounded request above has reached EOF before string/JSON allocation.
                    val bytes = response.body?.string().orEmpty()
                    if (!isCurrent(expected) || !interceptor.isCurrent(binding)) throw AdminFailure(null, "This account has changed. Reopen Account.", method != "GET")
                    val document = if (bytes.isBlank()) JsonNull else runCatching { json.parseToJsonElement(bytes) }.getOrElse {
                        throw AdminFailure(response.code, "The server returned an unreadable response. Refresh to check the result.", method != "GET")
                    }
                    val envelope = document as? JsonObject
                    val error = envelope?.get("error")?.let { if (it is JsonPrimitive) it.contentOrNull else (it as? JsonObject)?.text("message") }
                    if (!response.isSuccessful || (envelope?.text("status")?.let { it.isNotEmpty() && it != "success" } == true && envelope.containsKey("data"))) {
                        throw AdminFailure(response.code, if (response.code >= 500) "The server could not finish this request. Refresh to check the result before trying again." else error?.takeIf { it.isNotBlank() } ?: envelope?.text("message")?.takeIf { it.isNotBlank() } ?: when(response.code) {
                            401 -> "Your session has expired. Sign in again."
                            403 -> "This action requires permission and a password sign-in."
                            409 -> "This item changed on the server. Review the latest version before saving."
                            else -> "Couldn't complete this request (${response.code})."
                        }, method != "GET" && response.code >= 500)
                    }
                    // Libraries may report an error envelope with HTTP 200 and no data.
                    if (envelope?.text("status") == "error") throw AdminFailure(response.code, error ?: envelope.text("message"), method != "GET")
                    if (envelope?.containsKey("data") == true && envelope.containsKey("status")) envelope["data"] ?: JsonNull else document
                }
            } catch (failure: IOException) {
                throw AdminFailure(null, if (method == "GET") "Couldn't reach the server. Check the connection and try again." else "The result is uncertain. Refresh to check what was saved before trying again.", method != "GET")
            }
        }
    }
    /** The status that a browser gets at [address] before anybody signs in, or nothing without an answer. */
    internal suspend fun visit(address: String): Int? = withContext(Dispatchers.IO) {
        try {
            visitor.newCall(Request.Builder().url(address).head().build()).execute().use { it.code }
        } catch (_: IOException) {
            null
        }
    }
    suspend inline fun <reified T> read(expected: AdminIdentity, path: String): T = json.decodeFromJsonElement(request(expected, path))
    suspend fun users(expected: AdminIdentity): List<AdminUser> {
        val result = mutableListOf<AdminUser>()
        do {
            val page = read<AdminUserPage>(expected, "/users?include_inactive=true&limit=1000&offset=${result.size}")
            result += page.users
            if (page.users.isEmpty() && result.size < page.total) throw AdminFailure(null, "The user list is incomplete. Refresh before making changes.")
        } while (result.size < page.total)
        return result
    }
}
