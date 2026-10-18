package com.ferrex.android.core.companion

import androidx.media3.common.C
import com.ferrex.android.core.companion.wire.Track
import com.ferrex.android.core.playback.PlaybackTrackOptions
import com.ferrex.android.core.playback.PlaybackTrackSnapshot

/** Remote observations use the same language names as the local track picker. IDs remain untouched. */
internal fun Track.companionLabel(subtitle: Boolean, index: Int): String = PlaybackTrackOptions.formatTrackTitle(
    PlaybackTrackSnapshot(trackIndex = index, label = label.takeUnless { it.equals(language, ignoreCase = true) }, language = language),
    if (subtitle) C.TRACK_TYPE_TEXT else C.TRACK_TYPE_AUDIO, index)
