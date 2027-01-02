package com.ferrex.android.core.broadcast

import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.api.ferrexTransport
import com.ferrex.android.core.channels.ChannelBinding
import com.ferrex.android.core.channels.ChannelCredentials
import java.io.IOException
import java.util.UUID
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.*
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody

private const val ROOT = "/api/v1/live"
private const val LIMIT = 24L * 1024 * 1024
private val wire = Json { ignoreUnknownKeys = true }

internal class BroadcastFailure(val reason: String, val status: Int? = null) : IOException(reason)

internal fun Throwable.liveReason(): String =
    (this as? BroadcastFailure)?.reason
        ?: "Live TV did not respond. Check your connection and try again."

/** No redirection of credentials, replay of recorder writes, or persistent session tickets. */
internal class BroadcastTransport(
    private val scope: CoroutineScope,
    private val capture: (ChannelBinding) -> ChannelCredentials?,
    private val canTune: () -> Boolean,
) {
    private val http =
        OkHttpClient.Builder()
            .ferrexTransport()
            .followRedirects(false)
            .followSslRedirects(false)
            .retryOnConnectionFailure(false)
            .readTimeout(32, TimeUnit.SECONDS)
            .callTimeout(45, TimeUnit.SECONDS)
            .build()

    fun session(binding: ChannelBinding) = Session(binding)

    internal inner class Session(private val binding: ChannelBinding) {
        private fun origin() = ServerConfig.transportUrl(binding.origin).trimEnd('/').toHttpUrl()

        private fun path(endpoint: String) =
            (origin().toString().trimEnd('/') + ROOT + endpoint).toHttpUrl()

        fun current() = capture(binding)?.stillCurrent?.invoke() == true

        // Programme and recording lists can be several megabytes. Keep the
        // native input and playback thread responsive while decoding them.
        private suspend fun <T> listing(
            type: kotlinx.serialization.DeserializationStrategy<T>,
            data: JsonElement,
        ): T {
            val result = withContext(Dispatchers.Default) { wire.decodeFromJsonElement(type, data) }
            if (!current()) throw BroadcastFailure("Session changed. Reload the guide.")
            return result
        }

        /**
         * Read the grants only. A nil station also prevents programme requests on older servers
         * that round a zero limit up to one. This optional read cannot fail personal Channels.
         */
        suspend fun access(): BroadcastAccess =
            try {
                val url =
                    path("/guide")
                        .newBuilder()
                        .addQueryParameter("limit", "0")
                        .addQueryParameter("channel", UUID(0L, 0L).toString())
                        .build()
                listing(BroadcastGuide.serializer(), send(url)).access
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                BroadcastAccess.Hidden
            }

        suspend fun guide(q: GuideQuery): BroadcastGuide {
            val url =
                path("/guide")
                    .newBuilder()
                    .addQueryParameter("limit", GuideQuery.PAGE.toString())
                    .addQueryParameter("offset", q.offset.toString())
                    .addQueryParameter("q", q.query)
                    .addQueryParameter("show_hidden", q.hidden.toString())
                    .addQueryParameter("favourites", q.favourites.toString())
            q.start?.let {
                url.addQueryParameter("start", it.toString())
                url.addQueryParameter("end", (it + GuideQuery.WINDOW).toString())
            }
            return listing(BroadcastGuide.serializer(), send(url.build())).also {
                require(it.version == 1)
            }
        }

        suspend fun schedule() = listing(BroadcastSchedule.serializer(), send(path("/recordings")))

        suspend fun command(command: JsonObject) =
            listing(
                BroadcastSchedule.serializer(),
                send(path("/recordings"), "POST", command),
            )

        suspend fun open(target: Tune): ScreenTicket {
            if (!canTune())
                throw BroadcastFailure("Close the current player before tuning a live channel.")
            val ticket =
                wire.decodeFromJsonElement(
                    ScreenTicket.serializer(),
                    send(path("/screens"), "POST", target.body()),
                )
            validateTicket(ticket)
            return ticket
        }

        private fun screen(ticket: ScreenTicket, positionMs: Long?) =
            path("/screens/" + ticket.id)
                .newBuilder()
                .apply {
                    if (ticket.start_at_beginning && positionMs != null && positionMs > 0L) {
                        addQueryParameter("position_ms", positionMs.toString())
                    }
                }
                .build()

        suspend fun renew(ticket: ScreenTicket, positionMs: Long? = null): Signal {
            if (!canTune()) throw BroadcastFailure("Another player is active.")
            try {
                return wire.decodeFromJsonElement(
                    Signal.serializer(),
                    send(screen(ticket, positionMs), "POST", buildJsonObject {}),
                )
            } catch (failure: BroadcastFailure) {
                if (failure.status != 404 && failure.status != 410) throw failure
                throw BroadcastFailure(
                    "This viewing session ended. It may be open on another screen. Choose Watch to reopen it here.",
                    failure.status,
                )
            }
        }

        fun close(ticket: ScreenTicket, positionMs: Long? = null) {
            scope.launch {
                try {
                    send(screen(ticket, positionMs), "DELETE")
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {}
            }
        }

        /** A media decoder can request only this HLS directory. No login bearer is installed. */
        fun decoder(ticket: ScreenTicket): Decoder {
            validateTicket(ticket)
            val url = (origin().toString().trimEnd('/') + ticket.manifest).toHttpUrl()
            val folder = url.encodedPath.substringBeforeLast('/') + "/"
            val client =
                http
                    .newBuilder()
                    .addInterceptor { chain ->
                        val target = chain.request().url
                        if (
                            !current() ||
                                target.scheme != url.scheme ||
                                target.host != url.host ||
                                target.port != url.port ||
                                !target.encodedPath.startsWith(folder) ||
                                target.queryParameter("key") != url.queryParameter("key")
                        )
                            throw IOException("Presentation ended")
                        chain.proceed(chain.request())
                    }
                    .build()
            return Decoder(url, client)
        }

        private suspend fun send(
            url: HttpUrl,
            method: String = "GET",
            body: JsonObject? = null,
        ): JsonElement {
            binding.validate()
            val credentials =
                capture(binding)?.takeIf { it.stillCurrent() }
                    ?: throw BroadcastFailure("Sign in again to use Live TV.")
            val request =
                Request.Builder()
                    .url(url)
                    .header("Accept", "application/json")
                    .method(
                        method,
                        body?.toString()?.toRequestBody("application/json".toMediaType()),
                    )
                    .build()
            val call =
                http
                    .newBuilder()
                    .addNetworkInterceptor { chain ->
                        if (!credentials.stillCurrent() || chain.request().url != url)
                            throw IOException("Account changed")
                        chain
                            .proceed(
                                chain
                                    .request()
                                    .newBuilder()
                                    .header("Authorization", "Bearer " + credentials.bearer)
                                    .build()
                            )
                            .also { credentials.answered(it.code) }
                    }
                    .build()
                    .newCall(request)
            val result =
                suspendCancellableCoroutine<JsonElement> { cont ->
                    cont.invokeOnCancellation { call.cancel() }
                    call.enqueue(
                        object : Callback {
                            override fun onFailure(call: Call, e: IOException) {
                                cont.resumeWithException(BroadcastFailure(e.liveReason()))
                            }

                            override fun onResponse(call: Call, response: Response) {
                                try {
                                    cont.resume(response.use { read(it) })
                                } catch (e: Exception) {
                                    cont.resumeWithException(
                                        BroadcastFailure(e.liveReason(), response.code)
                                    )
                                }
                            }
                        }
                    )
                }
            if (!credentials.stillCurrent())
                throw BroadcastFailure("Session changed. Reload the guide.")
            return result
        }
    }
}

internal class Decoder(val url: HttpUrl, val http: OkHttpClient)

internal fun validateTicket(t: ScreenTicket) {
    require(UUID.fromString(t.id).toString() == t.id)
    val expected = ROOT + "/screens/" + t.id + "/index.m3u8?key="
    require(t.manifest.startsWith(expected))
    val key = t.manifest.removePrefix(expected)
    require(key.length == 36 && UUID.fromString(key).toString() == key)
}

private fun read(r: Response): JsonElement {
    if (r.code == 204) return JsonNull
    val source = r.body?.source() ?: throw BroadcastFailure("Empty Live TV response.")
    val limit = if (r.isSuccessful) LIMIT else 8192L
    if (source.request(limit + 1))
        throw BroadcastFailure("This guide is too large. Narrow the search.")
    val body = source.readUtf8()
    if (!r.isSuccessful) {
        val message =
            runCatching {
                    val envelope = wire.parseToJsonElement(body).jsonObject
                    (envelope["error"] as? JsonObject)?.get("message")?.jsonPrimitive?.contentOrNull
                }
                .getOrNull()
        throw BroadcastFailure(
            message?.take(400)
                ?: when (r.code) {
                    401 -> "Sign in again to use Live TV."
                    403 -> "This account does not have permission."
                    404 -> "This source or recording is unavailable."
                    409 -> "Check recording conflicts and tuner availability."
                    else -> "The server could not complete that action."
                },
            r.code,
        )
    }
    return wire.parseToJsonElement(body).jsonObject.getValue("data")
}
