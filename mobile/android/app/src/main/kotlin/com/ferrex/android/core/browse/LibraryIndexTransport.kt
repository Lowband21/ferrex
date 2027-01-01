package com.ferrex.android.core.browse

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport
import com.ferrex.connectivity.CatalogDispatch
import com.ferrex.connectivity.CatalogRequestHandle
import com.ferrex.connectivity.CatalogResult
import com.ferrex.connectivity.FeatureGrant
import com.ferrex.connectivity.FeatureMethod
import com.ferrex.connectivity.FeatureRequestException

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

internal sealed interface LibraryIndexResult<out T> {
    data class Success<T>(val value: T) : LibraryIndexResult<T>
    data class Unsupported(val message: String) : LibraryIndexResult<Nothing>
    data class Failure(val message: String, val status: Int? = null, val unreachable: Boolean = false) : LibraryIndexResult<Nothing>
    data class Preparing(val retryAfterSeconds: Long) : LibraryIndexResult<Nothing>
    data class Incomplete(val matched: Int, val resolved: Int, val missing: Int) : LibraryIndexResult<Nothing>
}

internal fun LibraryIndexBinding.catalogGrant() = FeatureGrant(
    route.identity.accountId, route.identity.serverId, policy, corpus, route.permittedLibraries.sorted(),
)

internal interface LibraryIndexTransport {
    fun isCurrent(binding: LibraryIndexBinding): Boolean
    suspend fun capabilities(binding: LibraryIndexBinding): LibraryIndexResult<LibraryIndexCapabilities>
    /** [request]'s answer, decoded and checked against it by client-core; the session's checks are the caller's. */
    suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogIndex>
}

/** A captured bearer/authority owns both capability negotiation and its scoped read. No legacy fallback. */
internal class OkHttpLibraryIndexTransport(
    private val capture: (LibraryIndexBinding) -> LibraryIndexCredentials?,
) : LibraryIndexTransport {
    private val client = OkHttpClient.Builder().ferrexTransport().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS).build()
    internal fun catalogCredentials(binding: LibraryIndexBinding) = capture(binding)
    override fun isCurrent(binding: LibraryIndexBinding): Boolean = capture(binding)?.stillCurrent?.invoke() == true
    override suspend fun capabilities(binding: LibraryIndexBinding) =
        execute(binding, "/api/v1/libraries/indices/capabilities", null, true) { decodeLibraryIndexCapabilities(it.code, it.retryAfter, it.bytes) }
    override suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest) =
        execute(binding, request.path, request.body, false) { decodeLibraryIndexAnswer(request, it.code, it.retryAfter, it.bytes) }

    /** Only the shared request handle selects the path, version and maximum body size.
     * Preserve a failed position command for reconciliation by the caller. */
    suspend fun catalog(binding: LibraryIndexBinding, call: CatalogRequestHandle): LibraryIndexResult<CatalogResult> {
        if (!isCurrent(binding)) return LibraryIndexResult.Failure("Catalog access expired")
        val grant = binding.catalogGrant()
        val dispatch = try { call.request(grant) } catch (_: FeatureRequestException) {
            return LibraryIndexResult.Failure("Catalog access changed")
        }
        val request = dispatch.request
        // Only the two playback-aware reads and writes negotiate a
        // playlist context. Keep the rest of the catalog query-free.
        val negotiation = request.query.singleOrNull()
        val playlist = (request.path == "/api/v1/catalog/playlists" || request.path == "/api/v1/catalog/play-queue") &&
            negotiation?.name == "listening" && negotiation.value == "1"
        if (!request.path.startsWith("/api/v1/catalog/") || (request.query.isNotEmpty() && !playlist) ||
            request.method != (if (request.body == null) FeatureMethod.GET else FeatureMethod.POST)) {
            return LibraryIndexResult.Failure("Unsupported catalog request")
        }
        val endpoint = if (playlist) request.path + "?listening=1" else request.path
        return execute(binding, endpoint, request.body, false, dispatch) { received ->
            if (received.code == 426 || (received.code == 404 && request.method == FeatureMethod.GET)) {
                LibraryIndexResult.Unsupported("This server needs a compatible catalog version")
            } else if (received.code !in 200..299) {
                LibraryIndexResult.Failure("Catalog request refused", received.code)
            } else if (received.version != dispatch.version) {
                LibraryIndexResult.Unsupported("This server needs a compatible catalog version")
            } else try {
                LibraryIndexResult.Success(call.decode(grant, System.currentTimeMillis(), received.code.toUShort(),
                    received.retryAfter, received.bytes))
            } catch (_: com.ferrex.connectivity.ResponseException.Conflict) {
                // An otherwise successful reply can carry a newer scope.
                // Ask for fresh authority before displaying any of it.
                LibraryIndexResult.Failure("Catalog access changed", 409)
            }
        }
    }

    private suspend fun <T> execute(binding: LibraryIndexBinding, path: String, body: ByteArray?, capability: Boolean,
                                    catalog: CatalogDispatch? = null,
                                    decode: (Received.Body) -> LibraryIndexResult<T>): LibraryIndexResult<T> {
        val credentials = capture(binding) ?: return LibraryIndexResult.Failure("Library index authority changed; request not submitted")
        return try {
            val origin = ServerConfig.transportUrl(binding.origin).toHttpUrl()
            val dispatched = java.util.concurrent.atomic.AtomicBoolean()
            val bound = client.newBuilder().apply {
                // A connection kept from the last request may have died since. What only reads can be sent again.
                retryOnConnectionFailure(catalog?.request?.readOnly != false)
                if (path == "/api/v1/catalog/manage" && catalog?.request?.readOnly == false) {
                    readTimeout(120, TimeUnit.SECONDS)
                }
            }.addNetworkInterceptor { chain ->
                if (catalog?.request?.readOnly == false && !dispatched.compareAndSet(false, true)) {
                    throw IOException("Catalog write already dispatched")
                }
                val url = chain.request().url
                if (!credentials.stillCurrent() || url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                    !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw IOException("Library index authority changed")
                chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
            }.build()
            val builder = Request.Builder().url(origin.toString().trimEnd('/') + path).header("Accept", "application/json")
            if (catalog != null) builder.header(catalog.versionHeader, catalog.version)
            if (body == null) builder.get() else builder.post(body.toRequestBody("application/json; charset=utf-8".toMediaType()))
            val call = bound.newCall(builder.build())
            if (path == "/api/v1/catalog/manage" && catalog?.request?.readOnly == false) {
                call.timeout().timeout(120, TimeUnit.SECONDS)
            }
            val received = suspendCancellableCoroutine<Received> { continuation ->
                continuation.invokeOnCancellation { call.cancel() }
                call.enqueue(object : Callback {
                    override fun onFailure(call: Call, e: IOException) {
                        val unreachable = e is java.net.SocketException || e is java.net.UnknownHostException ||
                            e is java.io.InterruptedIOException || e is java.io.EOFException || e.cause is java.io.EOFException
                        continuation.resume(Received.Early(LibraryIndexResult.Failure("Library index request unavailable",
                            unreachable = catalog?.request?.readOnly == true && unreachable && credentials.stillCurrent())))
                    }
                    override fun onResponse(call: Call, response: Response) {
                        continuation.resume(response.use { receive(it, credentials, capability, catalog?.request?.maximumBytes?.toInt(), catalog?.versionHeader) })
                    }
                })
            }
            when (received) {
                is Received.Early -> received.result
                // Up to 32 MB: client-core decodes and checks it off the OkHttp dispatcher thread.
                is Received.Body -> withContext(Dispatchers.Default) {
                    if (!credentials.stillCurrent()) LibraryIndexResult.Failure("Library index response belongs to expired authority")
                    else decode(received).let { result ->
                        // Decoding a large index takes a while; authority may have ended meanwhile.
                        if (credentials.stillCurrent()) result else LibraryIndexResult.Failure("Library index response belongs to expired authority")
                    }
                }
            }
        } catch (cancelled: CancellationException) { throw cancelled }
        catch (_: Exception) { LibraryIndexResult.Failure("Library index request was not understood") }
    }

    private sealed interface Received {
        class Early(val result: LibraryIndexResult<Nothing>) : Received
        class Body(val code: Int, val retryAfter: String?, val bytes: ByteArray, val version: String?) : Received
    }

    /** Callback thread: authority and size checks plus the bounded body read only. */
    private fun receive(response: Response, credentials: LibraryIndexCredentials, capability: Boolean, limit: Int?, versionHeader: String?): Received {
        if (!credentials.stillCurrent()) return Received.Early(LibraryIndexResult.Failure("Library index response belongs to expired authority"))
        if (capability && response.code in listOf(404, 501)) return Received.Early(LibraryIndexResult.Unsupported("This server does not support library sorting and filters"))
        return try {
            val body = requireNotNull(response.body)
            val maximum = if (response.isSuccessful && !capability) (limit ?: LIBRARY_INDEX_MAX_BYTES).coerceIn(1, LIBRARY_INDEX_MAX_BYTES) else 65536
            require(body.contentLength() <= maximum)
            val bytes = body.byteStream().use { input ->
                val output = java.io.ByteArrayOutputStream(); val buffer = ByteArray(8192)
                while (true) {
                    val count = input.read(buffer); if (count < 0) break
                    require(output.size() + count <= maximum); output.write(buffer, 0, count)
                }
                output.toByteArray()
            }
            Received.Body(response.code, response.header("Retry-After"), bytes, versionHeader?.let { response.headers(it).singleOrNull() })
        } catch (_: Exception) { Received.Early(LibraryIndexResult.Failure("Library index response was not understood")) }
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
