package com.ferrex.android.core.playback.service

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import com.ferrex.android.core.playback.PlaybackArtwork
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.io.ByteArrayOutputStream

/** A small in-memory cover shared by the playing screen, lock screen and
 * notification. Never pass a remote path or a device cache key to Media3. */
internal class MusicArtwork {
    private val current = MutableStateFlow<PlaybackArtwork?>(null)
    val image = current.asStateFlow()
    private var loading: Job? = null

    fun clear() {
        loading?.cancel()
        loading = null
        current.value = null
    }

    fun select(scope: CoroutineScope, valid: () -> Boolean, load: suspend () -> ByteArray?) {
        clear()
        loading = scope.launch {
            try {
                yield()
                if (!valid()) return@launch
                val bytes = load() ?: return@launch
                if (!valid()) return@launch
                val result = withContext(Dispatchers.Default) { decode(bytes) } ?: return@launch
                ensureActive()
                if (valid()) {
                    current.value = result
                    MusicOutput.changed?.invoke()
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                // Playback never depends on decorative artwork.
            }
        }
    }

    private fun decode(bytes: ByteArray): PlaybackArtwork? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        val side = maxOf(options.outHeight, options.outWidth)
        if (side !in 1..16384) return null
        while (side / options.inSampleSize.coerceAtLeast(1) > 512) {
            options.inSampleSize = 2 * options.inSampleSize.coerceAtLeast(1)
        }
        options.inJustDecodeBounds = false
        val cover = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options) ?: return null
        val output = ByteArrayOutputStream()
        if (!cover.compress(Bitmap.CompressFormat.JPEG, 88, output)) return null
        return PlaybackArtwork(cover, output.toByteArray())
    }
}
