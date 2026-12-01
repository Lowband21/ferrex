@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)

package com.ferrex.android.core.playback.service

import android.graphics.Bitmap
import android.net.Uri
import androidx.media3.common.FlagSet
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.BitmapLoader
import com.ferrex.android.core.playback.PlaybackArtwork
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture

/** Pixels are already prepared off-thread. Avoid a second async decode restoring retired artwork. */
internal class ArtworkSessionBitmapLoader(private val artwork: () -> PlaybackArtwork?) : BitmapLoader {
    override fun supportsMimeType(mimeType: String) = mimeType == "image/png"
    override fun decodeBitmap(data: ByteArray): ListenableFuture<Bitmap> {
        val current = artwork()?.takeIf { it.encoded.contentEquals(data) }
        return if (current != null) Futures.immediateFuture(current.bitmap)
            else Futures.immediateFailedFuture(IllegalStateException("Playback artwork is no longer current"))
    }
    override fun loadBitmap(uri: Uri): ListenableFuture<Bitmap> =
        Futures.immediateFailedFuture(UnsupportedOperationException("Session artwork is supplied in memory"))
}

/** Decorates only the session's metadata; the decoder, timeline and control fences stay intact. */
internal class ArtworkSessionPlayer(player: Player, private val artwork: () -> ByteArray?) : ForwardingPlayer(player) {
    private val listeners = linkedMapOf<Player.Listener, Player.Listener>()
    private var publishedArtwork: ByteArray? = null

    override fun getMediaMetadata(): MediaMetadata = super.getMediaMetadata().buildUpon()
        .setArtworkUri(null)
        .setArtworkData(artwork(), MediaMetadata.PICTURE_TYPE_FRONT_COVER)
        .build()

    override fun addListener(listener: Player.Listener) {
        if (listener in listeners) return
        val decorated = object : Player.Listener by listener {
            override fun onMediaMetadataChanged(mediaMetadata: MediaMetadata) {
                listener.onMediaMetadataChanged(this@ArtworkSessionPlayer.mediaMetadata)
            }
        }
        listeners[listener] = decorated
        super.addListener(decorated)
    }

    override fun removeListener(listener: Player.Listener) {
        listeners.remove(listener)?.let { super.removeListener(it) }
    }

    fun refreshArtwork() {
        val next = artwork()
        if (publishedArtwork === next) return
        publishedArtwork = next
        val metadata = mediaMetadata
        val events = Player.Events(FlagSet.Builder().add(Player.EVENT_MEDIA_METADATA_CHANGED).build())
        listeners.keys.toList().forEach { listener ->
            listener.onMediaMetadataChanged(metadata)
            listener.onEvents(this, events)
        }
    }

    fun close() {
        listeners.values.forEach { super.removeListener(it) }
        listeners.clear()
        publishedArtwork = null
    }
}
