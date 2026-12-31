package com.ferrex.android.core.playback

import com.ferrex.android.core.api.ApiResult
import com.ferrex.connectivity.FilmSource
import com.ferrex.connectivity.FilmStart

sealed interface PlaybackPlayerState {
    data object Idle : PlaybackPlayerState

    data class Loading(
        val message: String = "Preparing playback…",
        val retryAttempt: Int = 0,
        val maxRetryAttempts: Int = 0,
        /** The server was lost, and the film goes on once it is back. */
        val reconnecting: Boolean = false,
    ) : PlaybackPlayerState

    data class Ready(
        val prepared: PreparedPlayback,
        val preparationId: Long = 0,
    ) : PlaybackPlayerState

    data class Error(
        val failure: PlaybackFailure,
        val actions: PlaybackRecoveryActions = PlaybackRecoveryActions.forFailure(failure),
        /** Would play if the viewer agreed. The failure's message says how it differs. */
        val offer: FilmSource? = null,
    ) : PlaybackPlayerState

    data class SessionInvalidated(
        val failure: PlaybackFailure,
    ) : PlaybackPlayerState
}

/** Semantic selections only; native track IDs and device volume are never portable. */
data class PlaybackTrackPreferences(val audioLanguage: String? = null, val subtitleLanguage: String? = null,
    val subtitlesDisabled: Boolean = false, val subtitleMode: String? = null)
data class PlaybackStartState(val playing: Boolean, val tracks: PlaybackTrackPreferences)

data class PreparedPlayback(
    val route: PlaybackRouteContract,
    /** The original file with its ticket. What [film] names is relative to it. */
    val streamUrl: String,
    val startPositionMs: Long,
    val ticketExpiresInSeconds: Long,
    val playWhenReady: Boolean = true,
    val trackPreferences: PlaybackTrackPreferences? = null,
    val playbackDefaults: PlaybackDefaults? = null,
    /** What the server said about this device and the film. Absent: the original, as it is. */
    val film: FilmStart? = null,
    val libraryVideo: ChannelLibraryVideo? = null,
    val episodeSequence: EpisodeSequence? = null,
    /** Only an excerpt ends before its file does. Nothing after this is loaded or reaches a decoder. */
    val endPositionMs: Long? = null,
) {
    val redactedStreamUrl: String = PlaybackDiagnosticLog.redact(streamUrl)
}

data class PlaybackRecoveryActions(
    val retry: Boolean,
    val changeServer: Boolean,
    val signOut: Boolean,
    val diagnostics: Boolean = true,
) {
    companion object {
        fun forFailure(failure: PlaybackFailure): PlaybackRecoveryActions = PlaybackRecoveryActions(
            retry = failure.userRetryable,
            changeServer = true,
            signOut = true,
            diagnostics = true,
        )

        fun sessionInvalidated(): PlaybackRecoveryActions = PlaybackRecoveryActions(
            retry = false,
            changeServer = true,
            signOut = true,
            diagnostics = true,
        )
    }
}

data class PlaybackFailure(
    val kind: PlaybackFailureKind,
    val message: String,
    val httpStatusCode: Int? = null,
    val autoRetryable: Boolean = false,
    val userRetryable: Boolean = true,
    /** The server's own name for what it refused, its `X-Media-Error`. */
    val mediaError: String? = null,
) {
    val isAuthFailure: Boolean
        get() = kind == PlaybackFailureKind.Unauthorized || kind == PlaybackFailureKind.Forbidden

    /** The server is away. Then nothing answers, or only a proxy or the app's own direct connection. */
    val isAbsence: Boolean
        get() = if (httpStatusCode == null) kind == PlaybackFailureKind.Network || kind == PlaybackFailureKind.Timeout
            else mediaError == null && httpStatusCode in 502..504
}

enum class PlaybackFailureKind {
    Unauthorized,
    Forbidden,
    /** The sign-in is fine, but the account may not play. */
    NotAllowed,
    MissingFile,
    InaccessibleFile,
    Unavailable,
    LibraryOffline,
    Network,
    Timeout,
    Server,
    UnsupportedFormat,
    UnsupportedVideo,
    UnsupportedAudio,
    UnsupportedContainer,
    VideoDecoder,
    AudioDecoder,
    Output,
    Decoder,
    Unknown,
}

object PlaybackFailureMapper {
    fun fromApiResult(result: ApiResult<*>): PlaybackFailure = when (result) {
        is ApiResult.HttpError -> fromHttpStatus(result.code, result.message, result.mediaError)
        is ApiResult.NetworkError -> PlaybackFailure(
            kind = PlaybackFailureKind.Network,
            message = result.message.ifBlank { "Network unavailable while preparing playback." },
            autoRetryable = true,
        )
        is ApiResult.ServerError -> PlaybackFailure(
            kind = PlaybackFailureKind.Server,
            message = result.message.ifBlank { "The server could not prepare playback." },
            autoRetryable = true,
        )
        ApiResult.EmptyBody -> PlaybackFailure(
            kind = PlaybackFailureKind.Server,
            message = "The server returned an empty playback response.",
            autoRetryable = true,
        )
        is ApiResult.ParseError -> PlaybackFailure(
            kind = PlaybackFailureKind.Server,
            message = "The playback response was not understood.",
            autoRetryable = false,
        )
        is ApiResult.Success -> PlaybackFailure(
            kind = PlaybackFailureKind.Unknown,
            message = "Playback failed unexpectedly.",
            autoRetryable = false,
        )
    }

    fun fromHttpStatus(statusCode: Int, message: String? = null, mediaError: String? = null): PlaybackFailure =
        fromRefusal(statusCode, message, mediaError).copy(mediaError = mediaError)

    private fun fromRefusal(statusCode: Int, message: String?, mediaError: String?): PlaybackFailure {
        when (mediaError) {
            "playback-not-allowed" -> return PlaybackFailure(
                PlaybackFailureKind.NotAllowed, "This account may not play films. An administrator of this server can allow it.",
                httpStatusCode = statusCode, autoRetryable = false)
            "file-inaccessible" -> return PlaybackFailure(
                PlaybackFailureKind.InaccessibleFile, "The server cannot access this media file. Check the library storage and try again.",
                httpStatusCode = statusCode, autoRetryable = false)
            "conversion-failed" -> return PlaybackFailure(
                PlaybackFailureKind.Server, "The server could not convert this video. Try playback again.",
                httpStatusCode = statusCode, autoRetryable = false)
            "playback-ended", "conversion-changed" -> return PlaybackFailure(
                PlaybackFailureKind.Unavailable, "The server ended this stream. Try playback again.",
                httpStatusCode = statusCode, autoRetryable = false)
        }
        return when (statusCode) {
        401 -> PlaybackFailure(
            kind = PlaybackFailureKind.Unauthorized,
            message = "Sign-in expired. Retry playback with a fresh ticket, or sign in again.",
            httpStatusCode = statusCode,
            autoRetryable = true,
            userRetryable = true,
        )
        403 -> PlaybackFailure(
            kind = PlaybackFailureKind.Forbidden,
            message = "Sign-in expired or access was refused. Retry playback, or sign in again.",
            httpStatusCode = statusCode,
            autoRetryable = true,
            userRetryable = true,
        )
        404 -> PlaybackFailure(
            kind = PlaybackFailureKind.MissingFile,
            message = "The media file is missing on the server. Retry after the library is available, change server, or sign out.",
            httpStatusCode = statusCode,
            autoRetryable = false,
        )
        410 -> PlaybackFailure(
            kind = PlaybackFailureKind.Unavailable,
            message = "This media is no longer available on the server. Retry after the library cache refreshes, change server, or sign out.",
            httpStatusCode = statusCode,
            autoRetryable = false,
        )
        // The server knows no form of this video that the device could play, and says why.
        422 -> unsupported(message?.takeIf { it.isNotBlank() } ?: "This device cannot play this video.").copy(httpStatusCode = statusCode)
        408, 429 -> PlaybackFailure(
            kind = PlaybackFailureKind.Timeout,
            message = "The stream timed out before playback could continue.",
            httpStatusCode = statusCode,
            autoRetryable = true,
        )
        503 -> PlaybackFailure(
            kind = PlaybackFailureKind.LibraryOffline,
            message = "The media library appears to be offline. Retry, change server, or sign out.",
            httpStatusCode = statusCode,
            autoRetryable = false,
        )
        in 500..599 -> PlaybackFailure(
            kind = PlaybackFailureKind.Server,
            message = "Ferrex could not stream this media. Retry playback, change server, sign out, or export diagnostics if it keeps failing.",
            httpStatusCode = statusCode,
            autoRetryable = true,
        )
        else -> PlaybackFailure(
            kind = PlaybackFailureKind.Unknown,
            message = message?.takeIf { it.isNotBlank() } ?: "Playback failed with HTTP $statusCode.",
            httpStatusCode = statusCode,
            autoRetryable = false,
        )
    }

    }

    fun network(message: String = "Network connection failed while streaming."): PlaybackFailure = PlaybackFailure(
        kind = PlaybackFailureKind.Network,
        message = message,
        autoRetryable = true,
    )

    fun timeout(message: String = "The stream connection timed out."): PlaybackFailure = PlaybackFailure(
        kind = PlaybackFailureKind.Timeout,
        message = message,
        autoRetryable = true,
    )

    fun unsupported(message: String = "This media format is not supported on this device."): PlaybackFailure = PlaybackFailure(
        kind = PlaybackFailureKind.UnsupportedFormat,
        message = message,
        autoRetryable = false,
        userRetryable = false,
    )

    fun decoder(message: String = "The device could not initialize a decoder for this media."): PlaybackFailure = PlaybackFailure(
        kind = PlaybackFailureKind.Decoder,
        message = message,
        autoRetryable = false,
        userRetryable = false,
    )

    fun unknown(message: String = "Playback failed unexpectedly."): PlaybackFailure = PlaybackFailure(
        kind = PlaybackFailureKind.Unknown,
        message = message,
        autoRetryable = false,
    )
}
