package com.ferrex.android.core.playback

import com.ferrex.android.core.diagnostics.DiagnosticLog

/** Fixed stage/reason codes only; never log media identities, URLs or credentials. */
internal fun playbackAdmissionRefused(stage: String, reason: String) {
    val message = "admission_refused stage=$stage reason=$reason"
    DiagnosticLog.warn("PlaybackAdmission", message, source = DiagnosticLog.Source.Playback)
    // The retained diagnostic remains available when a platform log sink is unavailable.
    runCatching { android.util.Log.w("FerrexPlayback", message) }
}
