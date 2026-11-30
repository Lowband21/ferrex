package com.ferrex.android.core.playback

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Per-file defaults resolved by the authenticated server for this library and account. */
@Serializable
data class PlaybackDefaults(
    val language: String? = null,
    val region: String? = null,
    @SerialName("subtitle_mode") val subtitleMode: String = "auto",
)
