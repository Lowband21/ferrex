@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.content.Intent
import androidx.media3.session.MediaButtonReceiver
import java.util.UUID

/** The platform receiver marks its start so an explicit intent to the exported service cannot play media. */
class FerrexMediaButtonReceiver : MediaButtonReceiver() {
    override fun shouldStartForegroundService(intent: Intent): Boolean {
        intent.putExtra(EXTRA_RECEIVER_PROOF, proof)
        return true
    }

    companion object {
        private const val EXTRA_RECEIVER_PROOF = "com.ferrex.android.playback.RECEIVER_PROOF"
        private val proof = UUID.randomUUID().toString()
        internal fun forwarded(intent: Intent) =
            intent.action == Intent.ACTION_MEDIA_BUTTON && intent.getStringExtra(EXTRA_RECEIVER_PROOF) == proof
    }
}
