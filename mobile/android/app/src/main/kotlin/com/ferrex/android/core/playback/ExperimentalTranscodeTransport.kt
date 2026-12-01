package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.core.api.ServerConfig
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.OkHttpClient
import okhttp3.HttpUrl.Companion.toHttpUrl
import java.util.concurrent.TimeUnit

/** Explicit developer opt-in. Normal builds never construct this transport. */
internal class ExperimentalTranscodeTransport(
    private val ticket: PlaybackTicketTransport,
    private val client: () -> OkHttpClient?,
    private val config: ServerConfig,
    private val capabilities: String,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
) : PlaybackTicketTransport {
    private val lock = Any()
    private var generation = 0L
    private var active: Pair<String, String>? = null
    private val json = FerrexApiClient.DefaultJson
    private fun url(media: String, session: String? = null) = config.requireUrl().toHttpUrl().newBuilder()
        .addPathSegments("api/v1/stream").addPathSegment(media).addPathSegment("transcode")
        .apply { session?.let { addPathSegment(it) } }.build()

    override fun close() {
        val old = synchronized(lock) { generation++; active.also { active = null } }
        old?.let { cancel(it) }
    }
    private fun cancel(session: Pair<String, String>) {
        val captured = client() ?: return
        scope.launch(io) {
            runCatching { captured.newCall(Request.Builder().url(url(session.first, session.second)).delete().build()).execute().close() }
        }
    }
    override suspend fun fetchTicket(mediaId: String): ApiResult<PlaybackTicket> {
        close()
        val capturedGeneration = synchronized(lock) { generation }
        val original = ticket.fetchTicket(mediaId)
        if (original !is ApiResult.Success) return original
        return withContext(io) {
            val captured = client() ?: return@withContext ApiResult.HttpError(403, "Playback session is no longer authorized")
            try {
                val capabilityObject = json.parseToJsonElement(capabilities) as? JsonObject
                    ?: return@withContext ApiResult.ParseError("Invalid experimental capabilities")
                val body = buildJsonObject { put("capabilities", capabilityObject) }.toString()
                val request = Request.Builder().url(url(mediaId)).post(body.toRequestBody("application/json".toMediaType())).build()
                captured.newBuilder().callTimeout(120, TimeUnit.SECONDS).readTimeout(120, TimeUnit.SECONDS).build()
                    .newCall(request).execute().use { response ->
                        if (!response.isSuccessful) return@withContext ApiResult.HttpError(response.code, "Experimental playback negotiation failed")
                        val started = json.decodeFromString<ApiEnvelope<Started>>(response.body?.string().orEmpty()).data
                            ?: return@withContext ApiResult.ParseError("Missing experimental playback plan")
                        val lease = started.session?.let { mediaId to it }
                        val installed = synchronized(lock) {
                            if (generation == capturedGeneration) { active = lease; true } else false
                        }
                        if (!installed) {
                            lease?.let { cancel(it) }
                            return@withContext ApiResult.HttpError(409, "Playback preparation retired")
                        }
                        ApiResult.Success(original.data.copy(transcodeSession = started.session))
                    }
            } catch (e: kotlinx.coroutines.CancellationException) { throw e }
            catch (_: Exception) { ApiResult.NetworkError("Experimental playback preparation failed") }
        }
    }
    @Serializable private data class Started(@SerialName("session_id") val session: String? = null)
}
