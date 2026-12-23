@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback

import android.net.Uri
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.datasource.ByteArrayDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.exoplayer.source.MediaSource
import androidx.media3.exoplayer.source.SingleSampleMediaSource
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import com.ferrex.connectivity.FilmStart
import com.ferrex.connectivity.FilmSubtitle
import com.ferrex.connectivity.FilmSubtitleChoice
import com.ferrex.connectivity.FilmSubtitleFormat
import com.ferrex.connectivity.FilmSubtitleSource

/** Enough for Media3 to open. A track that only the server can draw has no lines of its own. */
private val NO_LINES = DataSource.Factory { ByteArrayDataSource("WEBVTT\n\n".toByteArray()) }

/** Media3 puts the numbers of the merged sources in front. */
private val OWN_ID = Regex("""(?:\d+:)*ferrex-(file|drawn):(.+)""", RegexOption.DOT_MATCHES_ALL)

/** A subtitle track that this app added to what Media3 found in the film. */
internal data class AddedSubtitle(
    /** The same for the same subtitles in every form of a film. Media3's own ids are not. */
    val key: String,
    /** Only in the picture, once the server has drawn it there. The track itself stays empty. */
    val drawn: Boolean,
)

internal fun addedSubtitle(formatId: String?): AddedSubtitle? = formatId?.let(OWN_ID::matchEntire)
    ?.let { AddedSubtitle(it.groupValues[2], it.groupValues[1] == "drawn") }

internal fun FilmSubtitleChoice.key(): String? = when (this) {
    is FilmSubtitleChoice.Track -> "track:$v1"
    is FilmSubtitleChoice.File -> "file:$v1"
    FilmSubtitleChoice.Off -> null
}

/** The server's name for the subtitles Media3 shows. Null for some inside the original that it leaves to the player. */
internal fun FilmStart.choiceOf(track: Format): FilmSubtitleChoice? {
    val added = addedSubtitle(track.id)
    return subtitles.firstOrNull { subtitle ->
        if (added != null) subtitle.choice.key() == added.key
        else (subtitle.source as? FilmSubtitleSource.Player)?.name?.let { it == track.label } == true
    }?.choice
}

/**
 * A track for each of the film's subtitles that Media3 does not find by itself. It loads a file once the file's track
 * is chosen, so that a film with twenty of them starts as quickly as one without.
 */
internal fun FilmStart.addedSubtitles(network: DataSource.Factory, address: (String) -> Uri): List<MediaSource> =
    subtitles.mapNotNull { subtitle ->
        val key = subtitle.choice.key() ?: return@mapNotNull null
        when (val source = subtitle.source) {
            is FilmSubtitleSource.Player -> null
            is FilmSubtitleSource.File -> source.format.mimeType()
                ?.let { subtitle.track("ferrex-file:$key", address(source.address), it, network) }
            FilmSubtitleSource.Server -> subtitle.track("ferrex-drawn:$key", Uri.EMPTY, MimeTypes.TEXT_VTT, NO_LINES)
        }
    }

private fun FilmSubtitle.track(id: String, uri: Uri, mimeType: String, data: DataSource.Factory): MediaSource =
    SingleSampleMediaSource.Factory(data).setLoadErrorHandlingPolicy(DefaultLoadErrorHandlingPolicy(2)).createMediaSource(
        MediaItem.SubtitleConfiguration.Builder(uri).setId(id).setMimeType(mimeType).setLanguage(language).setLabel(title)
            .setSelectionFlags((if (isDefault) C.SELECTION_FLAG_DEFAULT else 0) or (if (forced) C.SELECTION_FLAG_FORCED else 0))
            .setRoleFlags((if (hearingImpaired) C.ROLE_FLAG_DESCRIBES_MUSIC_AND_SOUND else 0) or (if (commentary) C.ROLE_FLAG_COMMENTARY else 0))
            .build(), C.TIME_UNSET)

private fun FilmSubtitleFormat.mimeType(): String? = when (this) {
    FilmSubtitleFormat.ASS -> MimeTypes.TEXT_SSA
    FilmSubtitleFormat.SRT -> MimeTypes.APPLICATION_SUBRIP
    FilmSubtitleFormat.WEB_VTT -> MimeTypes.TEXT_VTT
    FilmSubtitleFormat.UNKNOWN -> null
}
