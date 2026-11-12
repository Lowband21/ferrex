package com.ferrex.android.ui.player

/** Correlates a late queue return with the actual caller and installed playback layer. */
internal data class QueueReturnOrigin(val launchId: Long,
    val caller: com.ferrex.presentation.core.CallerToken, val layer: ULong?)
