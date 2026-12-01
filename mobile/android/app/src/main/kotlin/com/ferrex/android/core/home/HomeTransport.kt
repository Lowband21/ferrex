package com.ferrex.android.core.home

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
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
    suspend fun read(binding: HomeBinding): ApiResult<HomeResponse>
    suspend fun read(binding: HomeBinding, sourcesVersion: Int): ApiResult<HomeResponse> =
        if (sourcesVersion == 1) read(binding) else ApiResult.ParseError("Source-aware Home read unavailable")
    suspend fun read(binding: HomeBinding, sourcesVersion: Int, channelResumeVersion: Int?): ApiResult<HomeResponse> =
        if (channelResumeVersion == null) read(binding, sourcesVersion) else ApiResult.ParseError("Unsupported Home channel resume version")
    suspend fun mutate(binding: HomeBinding, command: HomeCommand): ApiResult<HomeMutationResult>
}
/** Each call captures bearer/epoch before IO. Never install the application's refreshing client. */
internal class OkHttpHomeTransport(
    private val capture: (HomeBinding) -> HomeCredentials?,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) : HomeTransport {
    private val client = OkHttpClient.Builder().ferrexTransport().followRedirects(false).followSslRedirects(false)
        .authenticator(Authenticator.NONE).retryOnConnectionFailure(false).callTimeout(10, TimeUnit.SECONDS).build()
    override suspend fun capabilities(binding: HomeBinding) = execute<HomeCapabilities>(binding, "/api/v1/native-capabilities")
    override suspend fun read(binding: HomeBinding) = execute<HomeResponse>(binding, "/api/v1/home?include_hidden=true&limit=20")
    override suspend fun read(binding: HomeBinding, sourcesVersion: Int): ApiResult<HomeResponse> =
        if (sourcesVersion == 2) execute(binding, "/api/v1/home?include_hidden=true&limit=20&sources_version=2")
        else if (sourcesVersion == 1) read(binding) else ApiResult.ParseError("Unsupported Home source version")
    override suspend fun read(binding: HomeBinding, sourcesVersion: Int, channelResumeVersion: Int?): ApiResult<HomeResponse> =
        if (channelResumeVersion == null) read(binding, sourcesVersion)
        else if (sourcesVersion == 2 && channelResumeVersion == 1) execute(binding, "/api/v1/home?include_hidden=true&limit=20&sources_version=2&channel_resume_version=1")
        else ApiResult.ParseError("Unsupported Home channel resume version")
    override suspend fun mutate(binding: HomeBinding, command: HomeCommand): ApiResult<HomeMutationResult> {
        try { command.validate() } catch (_: Exception) { return ApiResult.ParseError("Invalid Home command; not submitted") }
        return when (command.kind) {
            HomeCommandKind.Layout -> execute<HomeLayoutResponse>(binding, command.endpoint, command).map { HomeMutationResult.Layout(it) }
            HomeCommandKind.Copy -> execute<HomeCopyResponse>(binding, command.endpoint, command).map { HomeMutationResult.Copy(it) }
            HomeCommandKind.Attach, HomeCommandKind.Detach -> execute<HomeSourceResponse>(binding, command.endpoint, command).map { HomeMutationResult.Source(it) }
        }
    }
    private suspend inline fun <reified T> execute(binding: HomeBinding, path: String, command: HomeCommand? = null): ApiResult<T> {
        val credentials = capture(binding) ?: return ApiResult.NetworkError("Home authority changed; not submitted")
        val result = executeCaptured<T>(binding, path, command, credentials)
        // Only an obsolete read may recapture credentials, once. The capture callback still
        // requires this exact account/server/grant binding. Writes retain their uncertain outcome.
        if (command != null || result !is ApiResult.NetworkError || credentials.stillCurrent()) return result
        val replacement = capture(binding) ?: return result
        return executeCaptured(binding, path, null, replacement)
    }
    private suspend inline fun <reified T> executeCaptured(binding: HomeBinding, path: String, command: HomeCommand?, credentials: HomeCredentials): ApiResult<T> {
        return withContext(io) {
            try {
                val origin = ServerConfig.transportUrl(binding.scope.origin).toHttpUrl()
                val boundClient = client.newBuilder().addNetworkInterceptor { chain ->
                    val url = chain.request().url
                    if (!credentials.stillCurrent() || url.scheme != origin.scheme || url.host != origin.host || url.port != origin.port ||
                        !url.encodedPath.startsWith(origin.encodedPath.trimEnd('/') + "/")) throw IOException("Home authority changed")
                    chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
                        .also { credentials.answered(it.code) }
                }.build()
                val builder = Request.Builder().url(origin.toString().trimEnd('/') + path).header("Accept", "application/json")
                if (command == null) builder.get() else builder.method(command.method, command.body.toRequestBody("application/json; charset=utf-8".toMediaType()))
                val call = boundClient.newCall(builder.build())
                // Includes body reading: cancellation closes the socket even after headers arrive.
                // Controller never cancels an accepted mutation when a view detaches.
                suspendCancellableCoroutine<ApiResult<T>> { continuation ->
                    continuation.invokeOnCancellation { call.cancel() }
                    call.enqueue(object : Callback {
                        override fun onFailure(call: Call, e: IOException) {
                            continuation.resume(ApiResult.NetworkError("Home acknowledgement unavailable"))
                        }
                        override fun onResponse(call: Call, response: Response) {
                            val result = response.use { parse<T>(it, credentials) }
                            continuation.resume(result)
                        }
                    })
                }
            } catch (cancelled: CancellationException) { throw cancelled }
            catch (_: Exception) { ApiResult.ParseError("Home request was not understood") }
        }
    }
    private inline fun <reified T> parse(response: Response, credentials: HomeCredentials): ApiResult<T> = try {
        val body = response.body
        if (body == null) ApiResult.EmptyBody else {
            val bytes = body.byteStream().use { input ->
                val out = java.io.ByteArrayOutputStream(); val buffer = ByteArray(8192)
                while (true) { val n = input.read(buffer); if (n < 0) break; require(out.size() + n <= 2_097_152); out.write(buffer, 0, n) }
                out.toByteArray()
            }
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
