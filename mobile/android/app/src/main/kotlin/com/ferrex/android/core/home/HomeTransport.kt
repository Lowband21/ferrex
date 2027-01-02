package com.ferrex.android.core.home

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.unanswered
import kotlinx.coroutines.*
import kotlinx.serialization.decodeFromString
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

internal interface HomeTransport {
    suspend fun capabilities(binding: HomeBinding): ApiResult<HomeCapabilities>
    /** [read]'s answer, decoded and checked against it by client-core; the session's checks are the caller's. */
    suspend fun read(binding: HomeBinding, read: HomeReadChoice): ApiResult<HomeResponse>
    suspend fun mutate(binding: HomeBinding, command: HomeCommand): ApiResult<HomeMutationResult>
}
/** Each call captures bearer/epoch before IO. Never install the application's refreshing client. */
internal class OkHttpHomeTransport(
    private val capture: (HomeBinding) -> HomeCredentials?,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) : HomeTransport {
    private val client = OkHttpClient.Builder().ferrexTransport().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS).build()
    override suspend fun capabilities(binding: HomeBinding) =
        execute(binding, "/api/v1/native-capabilities") { response, credentials -> answer(response, credentials, ::decodeHomeCapabilitiesAnswer) }
    override suspend fun read(binding: HomeBinding, read: HomeReadChoice) = execute(binding, read.path) { response, credentials ->
        answer(response, credentials) { status, retryAfter, body -> decodeHomeAnswer(read, status, retryAfter, body) }
    }
    override suspend fun mutate(binding: HomeBinding, command: HomeCommand): ApiResult<HomeMutationResult> {
        try { command.validate() } catch (_: Exception) { return ApiResult.ParseError("Invalid Home command; not submitted") }
        return when (command.kind) {
            HomeCommandKind.Layout -> execute(binding, command.endpoint, command) { r, c -> parse<HomeLayoutResponse>(r, c) }.map { HomeMutationResult.Layout(it) }
            HomeCommandKind.Copy -> execute(binding, command.endpoint, command) { r, c -> parse<HomeCopyResponse>(r, c) }.map { HomeMutationResult.Copy(it) }
            HomeCommandKind.Attach, HomeCommandKind.Detach -> execute(binding, command.endpoint, command) { r, c -> parse<HomeSourceResponse>(r, c) }.map { HomeMutationResult.Source(it) }
        }
    }
    private suspend fun <T> execute(binding: HomeBinding, path: String, command: HomeCommand? = null,
                                    handle: (Response, HomeCredentials) -> ApiResult<T>): ApiResult<T> {
        val credentials = capture(binding) ?: return ApiResult.NetworkError("Home authority changed; not submitted")
        val result = executeCaptured(binding, path, command, credentials, handle)
        // Only an obsolete read may recapture credentials, once. The capture callback still
        // requires this exact account/server/grant binding. Writes retain their uncertain outcome.
        if (command != null || result !is ApiResult.NetworkError || credentials.stillCurrent()) return result
        val replacement = capture(binding) ?: return result
        return executeCaptured(binding, path, null, replacement, handle)
    }
    private suspend fun <T> executeCaptured(binding: HomeBinding, path: String, command: HomeCommand?, credentials: HomeCredentials,
                                            handle: (Response, HomeCredentials) -> ApiResult<T>): ApiResult<T> {
        return withContext(io) {
            try {
                val origin = ServerConfig.transportUrl(binding.scope.origin).toHttpUrl()
                // A connection kept from the last request may have died since. What only reads can be sent again.
                val boundClient = client.newBuilder().retryOnConnectionFailure(command == null).addNetworkInterceptor { chain ->
                    val url = chain.request().url
                    if (!credentials.stillCurrent() || url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                        !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw IOException("Home authority changed")
                    chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
                        .also { credentials.answered(it.code) }
                }.build()
                val builder = Request.Builder().url(origin.toString().trimEnd('/') + path).header("Accept", "application/json")
                // Request the ordered projection only on a surface with a
                // library-qualified catalog renderer. Old servers ignore it.
                if (com.ferrex.android.BuildConfig.FLAVOR == "tv" && command == null &&
                    path.substringBefore('?') == "/api/v1/home" && builder.build().url.queryParameter("sources_version") == "2") {
                    builder.header("x-ferrex-home-collection-media", "1")
                }
                if (command == null) builder.get() else builder.method(command.method, command.body.toRequestBody("application/json; charset=utf-8".toMediaType()))
                val call = boundClient.newCall(builder.build())
                // Includes body reading: cancellation closes the socket even after headers arrive.
                // Controller never cancels an accepted mutation when a view detaches.
                suspendCancellableCoroutine<ApiResult<T>> { continuation ->
                    continuation.invokeOnCancellation { call.cancel() }
                    call.enqueue(object : Callback {
                        override fun onFailure(call: Call, e: IOException) {
                            if (!call.isCanceled() && credentials.stillCurrent()) credentials.unanswered()
                            continuation.resume(ApiResult.NetworkError("Home acknowledgement unavailable"))
                        }
                        override fun onResponse(call: Call, response: Response) {
                            if (response.unanswered) credentials.unanswered()
                            val result = response.use { handle(it, credentials) }
                            continuation.resume(result)
                        }
                    })
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ApiResult.ParseError("Home request was not understood") }
        }
    }
    /** At most 2 MiB of body, or null when there is none. */
    private fun bounded(response: Response): ByteArray? = response.body?.byteStream()?.use { input ->
        val out = java.io.ByteArrayOutputStream(); val buffer = ByteArray(8192)
        while (true) { val n = input.read(buffer); if (n < 0) break; require(out.size() + n <= 2_097_152); out.write(buffer, 0, n) }
        out.toByteArray()
    }
    /** A read's answer: refusals by status, as before; a success decoded by client-core. */
    private fun <T> answer(response: Response, credentials: HomeCredentials, decode: (Int, String?, ByteArray) -> ApiResult<T>): ApiResult<T> = try {
        val bytes = bounded(response)
        if (bytes == null) ApiResult.EmptyBody
        else if (!credentials.stillCurrent()) ApiResult.NetworkError("Home response belongs to expired authority")
        else if (!response.isSuccessful) ApiResult.HttpError(response.code, "HTTP ${response.code}")
        else if (bytes.all { it.toInt().toChar().isWhitespace() }) ApiResult.EmptyBody
        else decode(response.code, response.header("Retry-After"), bytes)
    } catch (_: IOException) { ApiResult.NetworkError("Home acknowledgement unavailable") }
    catch (_: Exception) { ApiResult.ParseError("Home response was not understood") }
    private inline fun <reified T> parse(response: Response, credentials: HomeCredentials): ApiResult<T> = try {
        val bytes = bounded(response)
        if (bytes == null) ApiResult.EmptyBody else {
            val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
            if (!credentials.stillCurrent()) ApiResult.NetworkError("Home response belongs to expired authority")
            else if (!response.isSuccessful) {
                val known = runCatching {
                    HomeJsonBounds.check(text)
                    homeJson.parseToJsonElement(text).jsonObject["error"]?.jsonObject?.get("message")?.jsonPrimitive?.content
                }.getOrNull()?.takeIf { it in setOf("home_layout_conflict", "home_catalog_conflict", "home_mutation_conflict", "home_source_version_required") }
                ApiResult.HttpError(response.code, known ?: "HTTP ${response.code}")
            } else if (text.isBlank()) ApiResult.EmptyBody else {
                HomeJsonBounds.check(text)
                val envelope = homeJson.decodeFromString<ApiEnvelope<T>>(text)
                if (envelope.status != null && envelope.status != "success") ApiResult.ServerError("Home response rejected")
                else envelope.data?.let { ApiResult.Success(it) } ?: ApiResult.ParseError("Missing Home data")
            }
        }
    } catch (_: IOException) { ApiResult.NetworkError("Home acknowledgement unavailable") }
    catch (_: Exception) { ApiResult.ParseError("Home response was not understood") }
}
private inline fun <T, R> ApiResult<T>.map(block: (T) -> R): ApiResult<R> = when (this) {
    is ApiResult.Success -> ApiResult.Success(block(data))
    is ApiResult.HttpError -> this
    is ApiResult.NetworkError -> this
    is ApiResult.ParseError -> this
    is ApiResult.ServerError -> this
    ApiResult.EmptyBody -> ApiResult.EmptyBody
}
