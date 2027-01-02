package com.ferrex.android.core.di

import com.ferrex.android.core.api.ServerConfig

import com.ferrex.android.core.api.ferrexTransport

import com.ferrex.android.core.api.ApiEnvelope
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.unanswered
import com.ferrex.android.core.api.FerrexApiClient
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.playback.EpisodeSequence
import com.ferrex.android.core.playback.FilmOpening
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PreparedPlayback
import com.ferrex.android.core.playback.refusedFor
import com.ferrex.android.core.playback.toHttp
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.decodeFromString
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

/** [answered] hears each answer's status, so a refusal reaches the connection lifecycle with this credential (D6), and
 * [unanswered] that the server gave none. */
internal class ChannelStreamCredentials(val bearer: String, val answered: (Int) -> Unit = {}, val unanswered: () -> Unit = {},
    val current: () -> Boolean) {
    override fun toString() = "ChannelStreamCredentials(redacted)"
}

/** Stream access is separate from the acknowledged viewing ticket; no Channel Start or ordinary resume/progress. */
internal class AcknowledgedChannelStreamPreparation(
    private val capture: (ChannelPlaybackContext) -> ChannelStreamCredentials?,
) {
    private val streams = CapturedPlaybackStreamPreparation()
    suspend fun prepare(context: ChannelPlaybackContext, route: PlaybackRouteContract, positionMs: Long?): ApiResult<PreparedPlayback> {
        val ticket = when (context) {
            is ChannelPlaybackContext.Finite -> context.ticket
            is ChannelPlaybackContext.Personal -> context.ticket.ticket
        }
        try {
            ticket.validate(); context.binding.validate(); channelUuid(route.targetMediaId)
            require(route.logicalMediaId == ticket.media_id.id && route.mediaType.routeValue == ticket.media_id.kind)
            require(positionMs == null || positionMs >= 0)
        } catch (_: Exception) { return ApiResult.ParseError("Channel stream context was not admitted") }
        val credentials = capture(context) ?: return ApiResult.NetworkError("Channel preparation authority changed")
        return streams.prepare(context.binding.origin, route, positionMs ?: ticket.resume_position_ms, credentials)
    }
}

/** Shared captured stream access; issued callers own context/position and viewing lifetime. */
internal class CapturedPlaybackStreamPreparation {
    @Serializable private data class StreamTicket(@SerialName("access_token") val token: String,
        @SerialName("expires_in") val expiresIn: Long,
        @SerialName("playback_defaults") val playbackDefaults: com.ferrex.android.core.playback.PlaybackDefaults? = null,
        @SerialName("episode_sequence") val episodeSequence: EpisodeSequence? = null)
    private val client = OkHttpClient.Builder().ferrexTransport().authenticator(Authenticator.NONE).proxyAuthenticator(Authenticator.NONE)
        .cookieJar(CookieJar.NO_COOKIES).followRedirects(false).followSslRedirects(false)
        // A connection kept from the last film may have died since. Everything asked here can be asked twice.
        .retryOnConnectionFailure(true)
        .callTimeout(10, TimeUnit.SECONDS).build()

    /**
     * [ownOrder] takes the viewer's order of the series along, and where it waits for them. A channel has a lineup of its
     * own, and a screen in one follows that.
     */
    suspend fun prepare(serverOrigin: String, route: PlaybackRouteContract, positionMs: Long, credentials: ChannelStreamCredentials,
        ownOrder: Boolean = false): ApiResult<PreparedPlayback> {
        if (positionMs < 0 || runCatching { channelUuid(route.targetMediaId) }.isFailure) return ApiResult.ParseError("Playback stream target was not admitted")
        val origin = try { ServerConfig.transportUrl(serverOrigin).toHttpUrl().also {
            require(it.username.isEmpty() && it.password.isEmpty() && it.query == null && it.fragment == null)
        } } catch (_: Exception) { return ApiResult.ParseError("Playback stream origin was not admitted") }
        if (!credentials.current()) return ApiResult.NetworkError("Playback preparation authority changed")
        val request = Request.Builder().url(origin.newBuilder().addPathSegments("api/v1/stream")
            .addPathSegment(route.targetMediaId).addPathSegment("ticket").build())
            .header("Accept", "application/json").get().build()
        val scoped = client.newBuilder().addNetworkInterceptor { chain ->
            if (!credentials.current()) throw IOException("Playback preparation authority changed")
            chain.proceed(chain.request().newBuilder().header("Authorization", "Bearer ${credentials.bearer}").build())
                .also { credentials.answered(it.code) }
        }.build()
        val ordered = ownOrder && route.mediaType == BrowseMediaType.Episode && route.channelOccurrence == null
        val film = currentCoroutineContext()[FilmOpening] ?: return ticket(scoped, request, origin, route, positionMs, credentials, ordered)
        film.calls = { scoped.newCall(it.toHttp(origin)) }
        return film.open(positionMs) { ticket(scoped, request, origin, route, positionMs, credentials, ordered) }
    }

    private suspend fun ticket(client: OkHttpClient, request: Request, origin: HttpUrl, route: PlaybackRouteContract,
        positionMs: Long, credentials: ChannelStreamCredentials, ordered: Boolean): ApiResult<PreparedPlayback> =
        suspendCancellableCoroutine { waiter ->
            val call = client.newCall(request)
            waiter.invokeOnCancellation { call.cancel() }
            call.enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) {
                    if (!call.isCanceled() && credentials.current()) credentials.unanswered()
                    waiter.resume(ApiResult.NetworkError("Playback stream authorization unavailable"))
                }
                override fun onResponse(call: Call, response: Response) {
                    if (response.unanswered) credentials.unanswered()
                    val result = response.use { reply ->
                        try {
                            if (!credentials.current()) return@use ApiResult.NetworkError("Playback preparation authority changed")
                            if (!reply.isSuccessful) return@use ApiResult.HttpError(reply.code, "Playback stream authorization refused", reply.refusedFor())
                            val body = reply.body ?: return@use ApiResult.EmptyBody
                            val bytes = body.byteStream().use { input ->
                                val out = java.io.ByteArrayOutputStream(); val buffer = ByteArray(4096)
                                while (true) { val n = input.read(buffer); if (n < 0) break; require(out.size() + n <= MOST_TICKET_BYTES); out.write(buffer, 0, n) }
                                out.toByteArray()
                            }
                            val envelope = FerrexApiClient.DefaultJson.decodeFromString<ApiEnvelope<StreamTicket>>(bytes.toString(Charsets.UTF_8))
                            require(envelope.status == null || envelope.status == "success")
                            val stream = requireNotNull(envelope.data)
                            require(stream.token.isNotBlank() && stream.token.length <= 65536 && stream.expiresIn > 0)
                            if (!credentials.current()) return@use ApiResult.NetworkError("Playback preparation authority changed")
                            val url = origin.newBuilder().addPathSegments("api/v1/stream").addPathSegment(route.targetMediaId)
                                .addQueryParameter("access_token", stream.token).build().toString()
                            ApiResult.Success(PreparedPlayback(route, url, positionMs, stream.expiresIn, playbackDefaults = stream.playbackDefaults,
                                episodeSequence = stream.episodeSequence.takeIf { ordered }))
                        } catch (_: IOException) { ApiResult.NetworkError("Playback stream authorization unavailable") }
                        catch (_: Exception) { ApiResult.ParseError("Playback stream authorization was not understood") }
                    }
                    waiter.resume(result)
                }
            })
        }

    private companion object {
        /** A ticket lists up to 8192 episodes, and each of them can also be one to stop after. */
        const val MOST_TICKET_BYTES = 1 shl 20
    }
}
