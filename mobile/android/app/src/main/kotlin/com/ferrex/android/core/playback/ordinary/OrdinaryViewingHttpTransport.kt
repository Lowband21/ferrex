package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.api.unanswered
import com.ferrex.android.core.companion.CompanionDelivery
import com.ferrex.android.core.companion.CompanionHttpBinding
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.receiver.ReceiverEndpointIdentity
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import okhttp3.Authenticator
import okhttp3.CookieJar
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream

internal sealed interface OrdinaryHttpResult<out T> {
    data class Success<T>(val value: T) : OrdinaryHttpResult<T>
    /** [absent]: nobody of the server's answered, as while it restarts. The same request finds out later what became of it. */
    data class Failure(val delivery: CompanionDelivery, val status: Int? = null, val code: String? = null,
        val absent: Boolean = false) : OrdinaryHttpResult<Nothing>
}
internal interface OrdinaryViewingTransport {
    val scope: ReceiverEndpointIdentity
    fun current(): Boolean
    suspend fun begin(body: String, channelOccurrence: WireUuid? = null): OrdinaryHttpResult<OrdinaryViewingBinding>
    suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt>
}
/** Captured actual Full-session/device/origin. No mutable interceptor, redirect or transparent retry. */
/** Ordinary HTTP access follows the current login; token rotation does not retire a player. */
internal class OrdinaryHttpBinding(val scope: ReceiverEndpointIdentity,
    private val valid: () -> Boolean,private val requestBuilder: (String) -> okhttp3.Request.Builder) {
    fun current()=valid()
    fun request(path: String)=requestBuilder(path)
    companion object {
        fun legacy(scope: ReceiverEndpointIdentity,binding: CompanionHttpBinding)=OrdinaryHttpBinding(scope,binding::current,binding::request)
    }
}
internal class OrdinaryViewingHttpTransport(
    override val scope: ReceiverEndpointIdentity,
    private val binding: OrdinaryHttpBinding,
    http: OkHttpClient,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) : OrdinaryViewingTransport {
    constructor(scope: ReceiverEndpointIdentity,binding: CompanionHttpBinding,http: OkHttpClient,
        io: CoroutineDispatcher=Dispatchers.IO): this(scope,OrdinaryHttpBinding.legacy(scope,binding),http,io)
    init { require(binding.scope==scope) }
    private val client = http.newBuilder().apply {
        interceptors().clear(); networkInterceptors().clear()
        authenticator(Authenticator.NONE); proxyAuthenticator(Authenticator.NONE); cookieJar(CookieJar.NO_COOKIES)
        followRedirects(false); followSslRedirects(false); retryOnConnectionFailure(false)
    }.build()
    override fun current() = binding.current()
    override suspend fun begin(body: String, channelOccurrence: WireUuid?): OrdinaryHttpResult<OrdinaryViewingBinding> {
        val query = channelOccurrence?.let { "?channel_occurrence=${it.value}" }.orEmpty()
        return post("/api/v1/watch/viewings$query", body)
    }
    override suspend fun observe(viewingId: WireUuid, body: String): OrdinaryHttpResult<OrdinaryViewingReceipt> =
        post("/api/v1/watch/viewings/${viewingId.value}/observations", body)
    private suspend inline fun <reified T> post(path: String, body: String): OrdinaryHttpResult<T> = withContext(io) {
        if (!current()) return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.NotDispatched, code = "ordinary_authority_changed")
        var dispatched = false
        try {
            require(body.toByteArray().size <= 65536)
            val request = binding.request(path).post(body.toRequestBody("application/json; charset=utf-8".toMediaType())).build()
            if (!current()) return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.NotDispatched, code = "ordinary_authority_changed")
            dispatched = true
            client.newCall(request).execute().use { response ->
                if (!current()) return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, code = "ordinary_authority_changed")
                if (response.unanswered) return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, response.code, absent = true)
                val bytes = ByteArrayOutputStream()
                val stream = response.body?.byteStream() ?: return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain)
                stream.use {
                    val buffer = ByteArray(8192)
                    while (true) {
                        val read = it.read(buffer); if (read < 0) break
                        if (bytes.size() + read > 131072) return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, code = "ordinary_response_too_large")
                        bytes.write(buffer,0,read)
                    }
                }
                val packet = connectedJson.parseToJsonElement(bytes.toString(Charsets.UTF_8.name())).jsonObject
                if (!response.isSuccessful) {
                    val code = (packet["error"] as? JsonObject)?.get("code")?.jsonPrimitive?.contentOrNull
                    return@withContext OrdinaryHttpResult.Failure(
                        if (response.code in setOf(400,401,403,404,405,409,410,413,422,429)) CompanionDelivery.Rejected else CompanionDelivery.Uncertain,
                        response.code, code)
                }
                if (packet["status"]?.jsonPrimitive?.content != "success" || !packet.containsKey("data") ||
                    (packet["error"] != null && packet["error"] != JsonNull)) return@withContext OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, code = "ordinary_response_invalid")
                val value = connectedJson.decodeFromJsonElement<T>(packet.getValue("data"))
                if (!current()) OrdinaryHttpResult.Failure(CompanionDelivery.Uncertain, code = "ordinary_authority_changed") else OrdinaryHttpResult.Success(value)
            }
        } catch (failure: Exception) {
            OrdinaryHttpResult.Failure(if (dispatched) CompanionDelivery.Uncertain else CompanionDelivery.NotDispatched,
                absent = failure is java.io.IOException)
        }
    }
}
