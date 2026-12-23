package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.connectivity.FeatureRequest
import com.ferrex.connectivity.FilmAnswer
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmLanguages
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmRecovery
import com.ferrex.connectivity.FilmSubtitleChoice
import com.ferrex.connectivity.FilmSubtitleMode
import com.ferrex.connectivity.FilmTrouble
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.suspendCancellableCoroutine
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import java.io.IOException
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.resume

private const val FILM_TAG = "FilmOpening"

/** This app's only player, by the name the server repeats. */
internal const val MEDIA3_PLAYER = "media3"

/** A call to the viewer's server with the credential playback was admitted with. Null once that is gone. */
internal typealias FilmCalls = (FeatureRequest) -> Call?

/**
 * One film or episode from its launch to its end: asks the server how this device plays it, and for another way
 * when it stops. The rules are ferrex-client-core's. This sends its requests and tells it what Media3 reports.
 *
 * The film rides along in the coroutine context while a stream is prepared. The ordinary, channel and received
 * launches each prepare below an owner that knows only its viewing and its credential, not what plays it.
 */
class FilmOpening internal constructor(
    private val film: FilmPlaybackHandle,
    private val device: suspend () -> FilmDevice,
) : AbstractCoroutineContextElement(FilmOpening) {
    companion object Key : CoroutineContext.Key<FilmOpening>

    /** What the viewer chose by hand so far. */
    internal var tracks: () -> PlaybackTrackPreferences? = { null }
    @Volatile internal var calls: FilmCalls = { null }
    @Volatile private var languages = FilmLanguages(null, null, null)

    /** The subtitles on the screen, or on their way there with another stream. */
    private var shown: FilmSubtitleChoice? = null

    /** The ones that what plays can show. */
    internal var settled: FilmSubtitleChoice? = null
        private set

    /** On the main thread, where the player and its tracks live. */
    internal fun begin() { languages = tracks().languages() }

    /** The viewer wants to try again, also what has failed before. */
    internal fun startOver() = film.startOver()

    /** The film from [positionMs] on, once [ticket] has admitted it. Both requests go out together. */
    internal suspend fun open(positionMs: Long, ticket: suspend () -> ApiResult<PreparedPlayback>): ApiResult<PreparedPlayback> = coroutineScope {
        val answer = async { ask(positionMs) }
        when (val admitted = ticket()) {
            is ApiResult.Success -> when (val how = answer.await()) {
                is FilmAnswer.Play -> {
                    PlaybackDiagnosticLog.info(FILM_TAG, "plays ${if (how.start.stream == null) "the original" else "a stream"}: ${how.start.note ?: "as it is"}")
                    ApiResult.Success(admitted.data.copy(film = how.start))
                }
                is FilmAnswer.Unplayable -> ApiResult.HttpError(422, how.message)
                is FilmAnswer.NoAnswer -> "The server did not say how to play this video.".let {
                    if (how.away) ApiResult.NetworkError(it) else ApiResult.ServerError(it)
                }
            }
            else -> { answer.cancel(); admitted }
        }
    }

    private suspend fun ask(positionMs: Long): FilmAnswer {
        val request = try { film.request(device(), languages, positionMs.coerceAtLeast(0).toULong()) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) {
                PlaybackDiagnosticLog.warn(FILM_TAG, "The device could not be described: ${failure.javaClass.simpleName}")
                return film.unanswered()
            }
        val reply = calls(request)?.reply(request.maximumBytes.toLong()) ?: return film.unanswered()
        return film.answered(reply.status.toUShort(), reply.retryAfter, reply.body)
    }

    /** How long to wait before asking again how to play the film, or null when the viewer has to know of [failure]. */
    internal fun stopped(failure: PlaybackFailure, positionMs: Long): Long? {
        val trouble = failure.trouble() ?: return null
        return when (val recovery = film.stopped(MEDIA3_PLAYER, trouble, positionMs.coerceAtLeast(0).toULong())) {
            is FilmRecovery.Ask -> recovery.afterSeconds.toLong() * 1_000
            FilmRecovery.GiveUp -> null
        }
    }

    /**
     * The viewer sees other subtitles, null for some that the server did not name. Whether only another stream has
     * them. Null where nothing changes.
     */
    internal fun choose(choice: FilmSubtitleChoice?): Boolean? {
        if (choice == shown) return null
        shown = choice
        return film.chooseSubtitle(choice).also { asks -> if (!asks) settled = choice }
    }

    /** The stream that was asked for plays. */
    internal fun replaced() { settled = shown }

    /** Nobody waits for it any more, or it does not come. The one before it goes on. */
    internal fun kept() { shown = settled; film.chooseSubtitle(settled) }

    /** The viewer has left. The server would notice by itself, only later. */
    internal fun close() {
        val request = film.closed() ?: return
        calls(request)?.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) = Unit
            override fun onResponse(call: Call, response: Response) = response.close()
        })
    }
}

/** Null where asking again does not help, as when this device has no output left. */
private fun PlaybackFailure.trouble(): FilmTrouble? = when {
    isAbsence -> FilmTrouble.Network
    httpStatusCode != null -> FilmTrouble.Refused(httpStatusCode.toUShort(), mediaError)
    else -> when (kind) {
        PlaybackFailureKind.UnsupportedVideo, PlaybackFailureKind.VideoDecoder -> FilmTrouble.Video
        PlaybackFailureKind.UnsupportedAudio, PlaybackFailureKind.AudioDecoder -> FilmTrouble.Audio
        PlaybackFailureKind.UnsupportedFormat, PlaybackFailureKind.UnsupportedContainer,
        PlaybackFailureKind.Decoder, PlaybackFailureKind.Unknown -> FilmTrouble.Unknown
        else -> null
    }
}

private fun PlaybackTrackPreferences?.languages() = FilmLanguages(this?.audioLanguage, this?.subtitleLanguage, when {
    this == null -> null
    subtitleMode == "auto" -> FilmSubtitleMode.AUTO
    subtitleMode == "on" -> FilmSubtitleMode.ON
    subtitleMode == "off" || subtitlesDisabled -> FilmSubtitleMode.OFF
    subtitleLanguage != null -> FilmSubtitleMode.ON
    else -> null
})

/** The same request for the server at [origin]. The caller adds the credential. */
internal fun FeatureRequest.toHttp(origin: HttpUrl): Request = Request.Builder()
    .url(origin.newBuilder().addPathSegments(path.removePrefix("/")).build())
    .header("Accept", "application/json")
    .method(method.name, body?.toRequestBody("application/json; charset=utf-8".toMediaType())).build()

private class FilmReply(val status: Int, val retryAfter: String?, val body: ByteArray)

/** Null when nothing usable came back. */
private suspend fun Call.reply(maximumBytes: Long): FilmReply? = suspendCancellableCoroutine { waiter ->
    waiter.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) { waiter.resume(null) }
        override fun onResponse(call: Call, response: Response) {
            waiter.resume(response.use { reply ->
                val source = reply.body?.source() ?: return@use null
                try {
                    source.request(maximumBytes + 1)
                    if (source.buffer.size > maximumBytes) null
                    else FilmReply(reply.code, reply.header("Retry-After"), source.buffer.readByteArray())
                } catch (_: IOException) { null }
            })
        }
    })
}
