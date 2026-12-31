package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.connectivity.FeatureRequest
import com.ferrex.connectivity.FilmAdvice
import com.ferrex.connectivity.FilmAnswer
import com.ferrex.connectivity.FilmDetail
import com.ferrex.connectivity.FilmDevice
import com.ferrex.connectivity.FilmLanguages
import com.ferrex.connectivity.FilmLoading
import com.ferrex.connectivity.FilmPlaybackHandle
import com.ferrex.connectivity.FilmQuality
import com.ferrex.connectivity.FilmRecovery
import com.ferrex.connectivity.FilmScale
import com.ferrex.connectivity.FilmSource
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

/** What a viewer can see of how a film plays. */
internal data class FilmView(
    val details: List<FilmDetail>,
    /** Null where there is nothing to choose from. */
    val scale: FilmScale?,
    /** The files that can play the title. Empty where that is one, or where another one would put people out of step. */
    val sources: List<FilmSource> = emptyList(),
) {
    /** The name of the control that opens what there is to choose. Null where that is nothing. */
    val choices: String? get() = when {
        sources.isEmpty() -> "Quality".takeIf { scale != null }
        scale == null -> "Source"
        else -> "Quality and source"
    }
}

/**
 * One film or episode from its launch to its end: asks the server how this device plays it, and for another way
 * when it stops. The rules are ferrex-client-core's. This sends its requests and tells it what Media3 reports.
 *
 * The film rides along in the coroutine context while a stream is prepared. The ordinary, channel and received
 * launches each prepare below an owner that knows only its viewing and its credential, not what plays it.
 */
class FilmOpening internal constructor(
    private val film: FilmPlaybackHandle,
    /** Milliseconds that never go back. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    private val limits: DecoderLimits = DecoderLimits(),
    private val prefersAudioDescription: () -> Boolean = { false },
    /** What it can play within these limits. */
    private val device: suspend (Map<String, Double>) -> FilmDevice,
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

    /** The server's last answer was what plays already. */
    @Volatile internal var unchanged = false
        private set

    /** What plays may not go on either: it takes more than the viewer allows by now, or others watch along and see another cut. */
    @Volatile internal var ends = false
        private set

    /** The server refused the film only because it has too much to do. */
    internal val busy: Boolean get() = film.busy()

    /** What would play if the viewer agreed. The refusal says how it differs from what they expect. */
    @Volatile internal var offer: FilmSource? = null
        private set

    /** The file that played last. */
    @Volatile internal var file: String = film.file()
        private set

    /** Whether the title's own file plays, and no other in its place. */
    internal val playsOwnFile: Boolean get() = film.playsOwnFile()

    /** Another film, opened after this one. What this one showed about the connection still holds. */
    internal fun next(media: String) = FilmOpening(film.next(clock().toULong(), media), clock, limits, prefersAudioDescription, device)

    /** On the main thread, where the player and its tracks live. */
    internal fun begin() { languages = tracks().languages().copy(preferAudioDescription = prefersAudioDescription()) }

    /** The viewer wants to try again, also what has failed before. */
    internal fun startOver() = film.startOver()

    /** The film from [positionMs] on, once [ticket] has admitted it. Both requests go out together. */
    internal suspend fun open(positionMs: Long, ticket: suspend () -> ApiResult<PreparedPlayback>): ApiResult<PreparedPlayback> = coroutineScope {
        ends = false
        offer = null
        val asked = async { ask(positionMs) }
        val admitted = ticket()
        if (admitted !is ApiResult.Success) {
            asked.cancel()
            // Whatever the server says to it, the player does not get that.
            forget()
            return@coroutineScope admitted
        }
        val reply = asked.await()
        when (val how = reply?.let { film.answered(it.status.toUShort(), it.retryAfter, it.body) } ?: film.unanswered()) {
            is FilmAnswer.Play -> {
                PlaybackDiagnosticLog.info(FILM_TAG, "plays ${if (how.start.stream == null) "the original" else "a stream"}: ${how.start.note ?: "as it is"}${if (how.same) ", as before" else ""}")
                unchanged = how.same
                if (film.file() != file) {
                    // Another file counts its tracks anew.
                    file = film.file()
                    shown = null
                    settled = null
                }
                // The ticket knows the opening and the credits of the title's own file. In another one they are elsewhere.
                val sequence = admitted.data.episodeSequence.let { if (playsOwnFile) it else it?.copy(markers = emptyList()) }
                ApiResult.Success(admitted.data.copy(film = how.start, episodeSequence = sequence))
            }
            is FilmAnswer.Unplayable -> {
                ends = how.ends
                offer = film.offered()?.let { offered -> film.sources().firstOrNull { it.file == offered } }
                ApiResult.HttpError(422, how.message)
            }
            is FilmAnswer.NoAnswer -> "The server did not say how to play this video.".let {
                if (how.away) ApiResult.NetworkError(it) else ApiResult.ServerError(it)
            }
        }
    }

    private suspend fun ask(positionMs: Long): FilmReply? {
        val known = limits.known
        val reply = ask(positionMs, known)
        // Nobody makes a smaller one. Slow is better than not at all.
        return if (reply?.status == 422 && known.isNotEmpty()) ask(positionMs, emptyMap()) else reply
    }

    /** Null when nothing usable came back. */
    private suspend fun ask(positionMs: Long, limits: Map<String, Double>): FilmReply? {
        val request = try { film.request(device(limits), languages, positionMs.coerceAtLeast(0).toULong()) }
            catch (cancelled: CancellationException) { throw cancelled }
            catch (failure: Exception) {
                PlaybackDiagnosticLog.warn(FILM_TAG, "The device could not be described: ${failure.javaClass.simpleName}")
                return null
            }
        return calls(request)?.reply(request.maximumBytes.toLong())
    }

    /** Nobody waits for the answer to the last request. */
    internal fun forget() { film.unanswered() }

    /** How long to wait before asking again how to play the film, or null when the viewer has to know of [failure]. */
    internal fun stopped(failure: PlaybackFailure, positionMs: Long): Long? {
        val trouble = failure.trouble() ?: return null
        return when (val recovery = film.stopped(MEDIA3_PLAYER, trouble, positionMs.coerceAtLeast(0).toULong())) {
            is FilmRecovery.Ask -> recovery.afterSeconds.toLong() * 1_000
            FilmRecovery.GiveUp -> null
        }
    }

    /** How the film loads, about once a second. What the connection calls for. */
    internal fun loading(loading: FilmLoading): FilmAdvice = film.loading(clock().toULong(), loading)

    /** So many [bytes] of the original came in [ms]. Whether to ask again how to play the film. */
    internal fun measured(bytes: Long, ms: Long): Boolean = film.measured(clock().toULong(), bytes.toULong(), ms.toULong())

    /** The most bits a second the viewer allows on this connection. [loading] says when to ask again. */
    internal fun allow(bitsPerSecond: Long?) = film.allow(bitsPerSecond?.toULong())

    /** This device is on another network now. */
    internal fun moved() = film.moved()

    /** This device does not show [picture] in time. Whether to ask again how to play the film. */
    internal fun struggles(picture: DecodedPicture): Boolean {
        PlaybackDiagnosticLog.warn(FILM_TAG, "The decoder is too slow for $picture")
        // Whoever chose the original by hand wants it all the same, but not what they get where it does not play.
        return !film.insists() && limits.lower(picture)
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

    /** The viewer chose how much of the film to get. Whether that takes another request. */
    internal fun choose(quality: FilmQuality): Boolean {
        if (quality == FilmQuality.ORIGINAL) limits.forget()
        return film.chooseQuality(quality)
    }

    /**
     * Others watch along, or where the film has to be is known in the title's own cut only, as on a channel. Then that one
     * plays, whatever the viewer picked for themselves. The next film would go on like that. Whether to ask again how to play
     * this one.
     */
    internal fun watchTogether(together: Boolean): Boolean = film.watchTogether(together)

    /** The viewer picked one of the files that can play the title. The next request says so. */
    internal fun pick(file: String) = film.pick(file)

    /** Whether this one of them plays. */
    internal fun plays(file: String): Boolean = film.sources().any { it.plays && it.file == file }

    /** What a viewer should know about how the film plays, in a few words. Null for the original. */
    internal fun note(): String? = film.note()

    /**
     * How the film plays, with a picture of [size] on the screen, over a connection that the player has seen carry
     * [speed] bits a second, and with the [soundtrack] at this place in the file.
     */
    internal fun view(size: Pair<Int, Int>?, speed: Long?, soundtrack: UInt?) = FilmView(film.details(soundtrack),
        film.scale(size?.first?.toUInt(), size?.second?.toUInt(), speed?.toULong()), film.sources())

    /** The stream that was asked for plays. */
    internal fun replaced() { settled = shown }

    /** Nobody waits for it any more, or it does not come. The one before it goes on. Whether it lacks what the viewer sees chosen. */
    internal fun kept(): Boolean {
        val lacking = shown != settled
        shown = settled
        film.chooseSubtitle(settled)
        film.kept()
        return lacking
    }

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
