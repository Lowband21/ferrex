package com.ferrex.android.core.watch

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.home.HomeJsonBounds
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.decodeFromString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.util.concurrent.TimeUnit

internal enum class GlobalWatchDelivery { NotDispatched, ReadOnly, Rejected, Uncertain }
internal sealed interface GlobalWatchReply<out T> {
    data class Success<T>(val value: T) : GlobalWatchReply<T>
    data class Failure(val message: String, val delivery: GlobalWatchDelivery, val code: String? = null) : GlobalWatchReply<Nothing>
}
internal class GlobalWatchCredentials(val bearer: String, val current: () -> Boolean)
internal interface GlobalWatchTransport {
    fun current(binding: GlobalWatchBinding): Boolean
    suspend fun query(binding: GlobalWatchBinding, query: GlobalWatchQuery): GlobalWatchReply<GlobalWatchResponse>
    suspend fun command(binding: GlobalWatchBinding, request: ManualWatchRequest, originalBody: String): GlobalWatchReply<ManualWatchReceipt>
    suspend fun previewBulk(binding:GlobalWatchBinding,request:BulkWatchPreviewRequest):GlobalWatchReply<BulkWatchReceipt> = GlobalWatchReply.Failure("Bulk watch is unavailable",GlobalWatchDelivery.ReadOnly)
    suspend fun bulkCommand(binding:GlobalWatchBinding,request:BulkWatchRequest,originalBody:String):GlobalWatchReply<BulkWatchReceipt> = GlobalWatchReply.Failure("Bulk watch is unavailable",GlobalWatchDelivery.NotDispatched)

}

/** Captured current authority only; no redirect, authenticator, cookie or implicit mutation retry. */
internal class OkHttpGlobalWatchTransport(client: OkHttpClient,
    private val capture: (GlobalWatchBinding) -> GlobalWatchCredentials?) : GlobalWatchTransport {
    private val client = client.newBuilder().apply { interceptors().clear(); networkInterceptors().clear() }
        .followRedirects(false).followSslRedirects(false).authenticator(Authenticator.NONE)
        .retryOnConnectionFailure(false).cookieJar(CookieJar.NO_COOKIES).callTimeout(15, TimeUnit.SECONDS).build()
    override fun current(binding: GlobalWatchBinding) = capture(binding)?.current?.invoke() == true
    override suspend fun query(binding: GlobalWatchBinding, query: GlobalWatchQuery): GlobalWatchReply<GlobalWatchResponse> {
        if (runCatching { query.validate() }.isFailure) return invalid()
        return execute(binding, "/api/v1/watch/global/query", globalWatchJson.encodeToString(GlobalWatchQuery.serializer(), query), false) {
            globalWatchJson.decodeFromJsonElement<GlobalWatchResponse>(it).also { value -> value.validateFor(query) }
        }
    }
    override suspend fun command(binding: GlobalWatchBinding, request: ManualWatchRequest, originalBody: String): GlobalWatchReply<ManualWatchReceipt> {
        if (runCatching {
                request.validate(); require(originalBody.toByteArray().size <= 8192)
                HomeJsonBounds.check(originalBody, maxString = 2048, maxArray = 4)
                require(manualWatchStrictJson.decodeFromString<ManualWatchRequest>(originalBody) == request)
            }.isFailure) return invalid()
        return execute(binding, "/api/v1/watch/commands", originalBody, true) {
            globalWatchJson.decodeFromJsonElement<ManualWatchReceipt>(it)
        }
    }
    override suspend fun previewBulk(binding:GlobalWatchBinding,request:BulkWatchPreviewRequest):GlobalWatchReply<BulkWatchReceipt> =
        execute(binding,"/api/v1/watch/bulk/preview",globalWatchJson.encodeToString(BulkWatchPreviewRequest.serializer(),request),false) {
            globalWatchJson.decodeFromJsonElement<BulkWatchReceipt>(it)
        }
    override suspend fun bulkCommand(binding:GlobalWatchBinding,request:BulkWatchRequest,originalBody:String):GlobalWatchReply<BulkWatchReceipt> {
        if(runCatching { require(originalBody.toByteArray().size<=65536);require(manualWatchStrictJson.decodeFromString<BulkWatchRequest>(originalBody)==request) }.isFailure) return invalid()
        return execute(binding,"/api/v1/watch/bulk",originalBody,true) {globalWatchJson.decodeFromJsonElement<BulkWatchReceipt>(it)}
    }
    private fun invalid() = GlobalWatchReply.Failure("Watch request is invalid", GlobalWatchDelivery.NotDispatched)
    private suspend fun <T> execute(binding: GlobalWatchBinding, path: String, body: String, mutation: Boolean,
        decode: (JsonElement) -> T): GlobalWatchReply<T> = withContext(Dispatchers.IO) {
        val credentials = capture(binding)?.takeIf { it.current() }
            ?: return@withContext GlobalWatchReply.Failure("Watch authority changed", GlobalWatchDelivery.NotDispatched)
        val uncertain = if (mutation) GlobalWatchDelivery.Uncertain else GlobalWatchDelivery.ReadOnly
        try {
            binding.validate()
            val origin = ServerConfig.transportUrl(binding.scope.origin).toHttpUrl()
            val bound = client.newBuilder().addNetworkInterceptor { chain ->
                val url = chain.request().url
                if (!credentials.current() || url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                    !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw IOException("Watch authority changed")
                chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
            }.build()
            val request = Request.Builder().url(origin.toString().trimEnd('/') + path).header("Accept", "application/json")
                .post(body.toRequestBody("application/json; charset=utf-8".toMediaType())).build()
            bound.newCall(request).execute().use { response ->
                val bytes = response.body?.byteStream()?.use { input ->
                    val out = ByteArrayOutputStream(); val buffer = ByteArray(4096)
                    while (true) { val n = input.read(buffer); if (n < 0) break; require(out.size() + n <= 131072); out.write(buffer, 0, n) }
                    out.toByteArray()
                } ?: return@withContext GlobalWatchReply.Failure("Watch response is empty", uncertain)
                val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
                HomeJsonBounds.check(text, maxString = 2048, maxArray = 64)
                val envelope = globalWatchJson.parseToJsonElement(text).jsonObject
                if (!response.isSuccessful) {
                    val error = envelope["error"] as? JsonObject
                    val code = error?.get("code")?.jsonPrimitive?.contentOrNull?.takeIf { it.matches(Regex("[a-z0-9_]{1,128}")) }
                    val rejected = (response.code in 400..499 || response.code==503 && code in setOf("watch_retry","channel_retry")) && error?.get("status")?.jsonPrimitive?.intOrNull == response.code &&
                        error?.get("delivery")?.jsonPrimitive?.contentOrNull == "rejected"
                    return@withContext GlobalWatchReply.Failure(error?.get("message")?.jsonPrimitive?.contentOrNull?.takeIf {it.length<=2048} ?: "Watch request returned HTTP ${response.code}",
                        if (mutation && rejected) GlobalWatchDelivery.Rejected else uncertain, code)
                }
                require(envelope["status"]?.jsonPrimitive?.content == "success")
                // A positive original receipt can settle historical storage; the owner alone fences current presentation.
                GlobalWatchReply.Success(decode(envelope.getValue("data")))
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { GlobalWatchReply.Failure("Watch request or response is unavailable", uncertain) }
    }
}
