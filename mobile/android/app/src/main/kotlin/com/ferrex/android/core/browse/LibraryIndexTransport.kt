package com.ferrex.android.core.browse

import com.ferrex.android.core.home.HomeJsonBounds
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CodingErrorAction
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

internal sealed interface LibraryIndexResult<out T> {
    data class Success<T>(val value: T) : LibraryIndexResult<T>
    data class Unsupported(val message: String) : LibraryIndexResult<Nothing>
    data class Failure(val message: String) : LibraryIndexResult<Nothing>
    data class Preparing(val retryAfterSeconds: Long) : LibraryIndexResult<Nothing>
    data class Incomplete(val matched: Int, val resolved: Int, val missing: Int) : LibraryIndexResult<Nothing>
}

internal interface LibraryIndexTransport {
    fun isCurrent(binding: LibraryIndexBinding): Boolean
    suspend fun capabilities(binding: LibraryIndexBinding): LibraryIndexResult<LibraryIndexCapabilities>
    suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogResponse>
}

/** A captured bearer/authority owns both capability negotiation and its scoped read. No legacy fallback. */
internal class OkHttpLibraryIndexTransport(
    private val capture: (LibraryIndexBinding) -> LibraryIndexCredentials?,
) : LibraryIndexTransport {
    private val client = OkHttpClient.Builder().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS).build()
    override fun isCurrent(binding: LibraryIndexBinding): Boolean = capture(binding)?.stillCurrent?.invoke() == true
    override suspend fun capabilities(binding: LibraryIndexBinding) =
        execute<LibraryIndexCapabilities>(binding, "/api/v1/libraries/indices/capabilities", null, true)
    override suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest) =
        execute<LibraryCatalogResponse>(binding, "/api/v1/libraries/indices/all", indexJson.encodeToString(request), false)

    private suspend inline fun <reified T> execute(binding: LibraryIndexBinding, path: String, body: String?, capability: Boolean): LibraryIndexResult<T> {
        val credentials = capture(binding) ?: return LibraryIndexResult.Failure("Library index authority changed; request not submitted")
        return try {
            val origin = binding.origin.toHttpUrl()
            val bound = client.newBuilder().addNetworkInterceptor { chain ->
                val url = chain.request().url
                if (!credentials.stillCurrent() || url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                    !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw IOException("Library index authority changed")
                chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
            }.build()
            val builder = Request.Builder().url(binding.origin.trimEnd('/') + path).header("Accept", "application/json")
            if (body == null) builder.get() else builder.post(body.toRequestBody("application/json; charset=utf-8".toMediaType()))
            val call = bound.newCall(builder.build())
            suspendCancellableCoroutine { continuation ->
                continuation.invokeOnCancellation { call.cancel() }
                call.enqueue(object : Callback {
                    override fun onFailure(call: Call, e: IOException) {
                        continuation.resume(LibraryIndexResult.Failure("Library index request unavailable"))
                    }
                    override fun onResponse(call: Call, response: Response) {
                        continuation.resume(response.use { parse<T>(it, credentials, capability) })
                    }
                })
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { LibraryIndexResult.Failure("Library index request was not understood") }
    }

    private inline fun <reified T> parse(response: Response, credentials: LibraryIndexCredentials, capability: Boolean): LibraryIndexResult<T> {
        if (!credentials.stillCurrent()) return LibraryIndexResult.Failure("Library index response belongs to expired authority")
        if (capability && response.code in listOf(404, 501)) return LibraryIndexResult.Unsupported("This server does not support library sorting and filters")
        return try {
            val body = requireNotNull(response.body)
            val maximum = if (response.isSuccessful && !capability) LIBRARY_INDEX_MAX_BYTES else 65536
            require(body.contentLength() <= maximum)
            val bytes = body.byteStream().use { input ->
                val output = java.io.ByteArrayOutputStream(); val buffer = ByteArray(8192)
                while (true) {
                    val count = input.read(buffer); if (count < 0) break
                    require(output.size() + count <= maximum); output.write(buffer, 0, count)
                }
                output.toByteArray()
            }
            val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
            HomeJsonBounds.check(text, maxArray = LIBRARY_INDEX_MAX_MEMBERS)
            if (!credentials.stillCurrent()) LibraryIndexResult.Failure("Library index response belongs to expired authority")
            else if (!response.isSuccessful) classifyIndexError(response.code, text, response.header("Retry-After"))
            else {
                val envelope = indexJson.parseToJsonElement(text).jsonObject
                require(envelope.getValue("status").jsonPrimitive.content == "success")
                LibraryIndexResult.Success(indexJson.decodeFromJsonElement<T>(envelope.getValue("data")))
            }
        } catch (_: Exception) { LibraryIndexResult.Failure("Library index response was not understood") }
    }

    companion object {
        /**
         * Regression-fixture decoder for the legacy rkyv archive; production reads never call it.
         * Decode Ferrex's rkyv-archived `IndicesResponse { content_version: u32, indices: Vec<u32> }`.
         *
         * Server builds use little-endian, 32-bit relative pointers. For this specific archive shape,
         * the root struct occupies the final 12 bytes: content version, vec relative pointer, vec len.
         */
        fun decodeArchivedIndices(bytes: ByteArray): Result<List<Int>> = runCatching {
            require(bytes.size >= 12) { "Index archive is too short" }
            val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
            val rootStart = bytes.size - 12
            val _contentVersion = buffer.getInt(rootStart)
            val relativePointer = buffer.getInt(rootStart + 4)
            val length = buffer.getInt(rootStart + 8)
            require(length >= 0) { "Index archive length is negative" }
            val dataStart = rootStart + 4 + relativePointer
            val dataBytes = length * Int.SIZE_BYTES
            require(dataStart >= 0 && dataStart + dataBytes <= bytes.size) { "Index archive vector is out of bounds" }
            List(length) { index -> buffer.getInt(dataStart + index * Int.SIZE_BYTES) }
        }
    }
}

internal val indexJson = Json { ignoreUnknownKeys = true; encodeDefaults = true; isLenient = false; coerceInputValues = false }

internal fun classifyIndexError(status: Int, text: String, retryAfter: String?): LibraryIndexResult<Nothing> {
    val preparing = runCatching {
        val error = indexJson.parseToJsonElement(text).jsonObject.getValue("error").jsonObject
        status == 409 && error["code"]?.jsonPrimitive?.content == "catalog_index_preparing" &&
            error["message"]?.jsonPrimitive?.content == "catalog_index_preparing" &&
            error["retry_after_seconds"]?.jsonPrimitive?.long == 1L && retryAfter == "1"
    }.getOrDefault(false)
    return when {
        preparing -> LibraryIndexResult.Preparing(1)
        status == 503 -> LibraryIndexResult.Failure("Couldn’t load library information. Try again or go back.")
        else -> LibraryIndexResult.Failure("Library index request returned HTTP $status")
    }
}
