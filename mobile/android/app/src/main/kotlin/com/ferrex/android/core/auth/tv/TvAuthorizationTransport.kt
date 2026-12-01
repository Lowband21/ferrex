package com.ferrex.android.core.auth.tv

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport

import kotlinx.coroutines.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

interface TvAuthorizationTransport {
    suspend fun discoverCapabilities(location: TvServerLocation): TvResult<TvCapabilities> = TvResult.Failed(TvFailure.Unavailable)
    suspend fun capabilities(server: TvServerBinding): TvResult<TvCapabilities>
    suspend fun create(server: TvServerBinding, request: TvCreate): TvResult<TvCreated>
    suspend fun poll(server: TvServerBinding, id: String, request: TvPoll): TvResult<TvStatus>
    suspend fun review(phone: TvPhoneBinding, request: TvReviewRequest): TvResult<TvReview>
    suspend fun decide(phone: TvPhoneBinding, id: String, request: TvDecision): TvResult<TvStatus>
    suspend fun decisionStatus(phone: TvPhoneBinding, id: String): TvResult<TvStatus>
    suspend fun redeem(server: TvServerBinding, id: String, request: TvAction): TvResult<TvRedemption>
    suspend fun cancel(server: TvServerBinding, id: String, request: TvAction): TvResult<TvStatus>
    suspend fun abandon(server: TvServerBinding, id: String, request: TvAction): TvResult<TvStatus>
}
internal val tvJson = Json { ignoreUnknownKeys = true; encodeDefaults = true; explicitNulls = true }

/** No body logging, redirects, automatic retries, cookies, shared auth interceptor or refresh. */
class OkHttpTvAuthorizationTransport(
    private val serverCurrent: (TvServerBinding) -> Boolean,
    private val capturePhone: (TvPhoneBinding) -> TvPhoneCredentials?,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val locationCurrent: (TvServerLocation) -> Boolean = { false },
) : TvAuthorizationTransport {
    private val client = OkHttpClient.Builder().ferrexTransport().followRedirects(false).followSslRedirects(false)
        .retryOnConnectionFailure(false).authenticator(Authenticator.NONE).callTimeout(20, TimeUnit.SECONDS).build()
    override suspend fun discoverCapabilities(location: TvServerLocation) = request<TvCapabilities>(null, "/capabilities", location = location)
    override suspend fun capabilities(server: TvServerBinding) = request<TvCapabilities>(server, "/capabilities")
    override suspend fun create(server: TvServerBinding, request: TvCreate) = request<TvCreated>(server, "/requests", tvJson.encodeToString(request), userAgent = request.device.user_agent)
    override suspend fun poll(server: TvServerBinding, id: String, request: TvPoll) = request<TvStatus>(server, path(id, "status"), tvJson.encodeToString(request))
    override suspend fun review(phone: TvPhoneBinding, request: TvReviewRequest) = request<TvReview>(phone.server, "/review", tvJson.encodeToString(request), phone)
    override suspend fun decide(phone: TvPhoneBinding, id: String, request: TvDecision) = request<TvStatus>(phone.server, path(id, "decision"), tvJson.encodeToString(request), phone)
    override suspend fun decisionStatus(phone: TvPhoneBinding, id: String) = request<TvStatus>(phone.server, path(id, "decision"), phone = phone)
    override suspend fun redeem(server: TvServerBinding, id: String, request: TvAction) = request<TvRedemption>(server, path(id, "redeem"), tvJson.encodeToString(request))
    override suspend fun cancel(server: TvServerBinding, id: String, request: TvAction) = request<TvStatus>(server, path(id, "cancel"), tvJson.encodeToString(request))
    override suspend fun abandon(server: TvServerBinding, id: String, request: TvAction) = request<TvStatus>(server, path(id, "abandon"), tvJson.encodeToString(request))
    private fun path(id: String, operation: String): String { canonicalUuid(id); return "/requests/$id/$operation" }

    private suspend inline fun <reified T> request(
        server: TvServerBinding?, suffix: String, body: String? = null, phone: TvPhoneBinding? = null,
        userAgent: String? = null, location: TvServerLocation = TvServerLocation(server!!.origin, server.generation),
    ): TvResult<T> {
        val credentials = phone?.let(capturePhone)
        val current = { (if (server == null) locationCurrent(location) else serverCurrent(server)) && (phone == null || credentials?.stillCurrent() == true) }
        if (!current()) return TvResult.Failed(TvFailure.StaleScope)
        return withContext(io) {
            if (!current()) return@withContext TvResult.Failed(TvFailure.StaleScope)
            try {
                val origin = ServerConfig.transportUrl(location.origin).toHttpUrl()
                require(origin.username.isEmpty() && origin.password.isEmpty() && origin.query == null && origin.fragment == null)
                val builder = Request.Builder().url(origin.toString().trimEnd('/') + "/api/v1/auth/tv" + suffix).header("Accept", "application/json")
                if (body == null) builder.get() else builder.post(body.toRequestBody("application/json; charset=utf-8".toMediaType()))
                userAgent?.let { builder.header("User-Agent", it) }
                credentials?.let { builder.header("Authorization", "Bearer ${it.bearer}") }
                val scoped = client.newBuilder().addNetworkInterceptor { chain ->
                    if (!current()) throw IOException("Obsolete TV authorization")
                    val url = chain.request().url
                    if (url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                        !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/api/v1/auth/tv/")) throw IOException("Invalid TV authorization origin")
                    chain.proceed(chain.request())
                }.build()
                val call = scoped.newCall(builder.build())
                suspendCancellableCoroutine<TvResult<T>> { continuation ->
                    continuation.invokeOnCancellation { call.cancel() }
                    call.enqueue(object : Callback {
                        override fun onFailure(call: Call, e: IOException) {
                            continuation.resume(TvResult.Failed(if (current()) TvFailure.Network else TvFailure.StaleScope))
                        }
                        override fun onResponse(call: Call, response: Response) {
                            val result = response.use { parse<T>(it, current) }
                            continuation.resume(result)
                        }
                    })
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { TvResult.Failed(TvFailure.InvalidRequest) }
        }
    }
    private inline fun <reified T> parse(response: Response, current: () -> Boolean): TvResult<T> = try {
        val bytes = response.body?.byteStream()?.use { stream ->
            val out = java.io.ByteArrayOutputStream(); val buffer = ByteArray(4096)
            while (true) { val n = stream.read(buffer); if (n < 0) break; require(out.size() + n <= 65_536); out.write(buffer, 0, n) }
            out.toByteArray()
        } ?: byteArrayOf()
        if (!current()) TvResult.Failed(TvFailure.StaleScope) else {
            val body = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
            if (!response.isSuccessful) {
                val code = runCatching { tvJson.parseToJsonElement(body).jsonObject["error"]?.jsonPrimitive?.content }.getOrNull()
                val failure = when (response.code to code) {
                    400 to "invalid_request" -> TvFailure.InvalidRequest
                    503 to "authorization_unavailable" -> TvFailure.Unavailable
                    404 to "authorization_not_found" -> TvFailure.NotFound
                    409 to "authorization_conflict" -> TvFailure.Conflict
                    403 to "authorization_denied" -> TvFailure.Denied
                    429 to "rate_limited" -> TvFailure.RateLimited
                    else -> if (response.code == 401) TvFailure.AuthenticationRequired else TvFailure.Http
                }
                TvResult.Failed(failure, if (failure == TvFailure.RateLimited) response.header("Retry-After")?.toIntOrNull()?.coerceIn(1, 86400) else null)
            } else {
                val envelope = tvJson.parseToJsonElement(body).jsonObject
                require(envelope["status"]?.jsonPrimitive?.content == "success")
                TvResult.Ok(tvJson.decodeFromJsonElement<T>(envelope.getValue("data")))
            }
        }
    } catch (_: IOException) { TvResult.Failed(TvFailure.Network) }
    catch (_: Exception) { TvResult.Failed(TvFailure.InvalidResponse) }
}
