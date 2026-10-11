package com.ferrex.android.core.appearance

import android.graphics.Bitmap
import android.graphics.ColorSpace
import com.ferrex.android.core.appearance.background.*
import java.lang.ref.WeakReference
import java.nio.ByteBuffer

enum class BackgroundTarget { Selected, Candidate }
enum class BackgroundVariant { Normal, Reduced }

/** Pixels are complete before publication. Consumers must retain this handle and never mutate it. */
class BackgroundImageHandle internal constructor(
    val identity: String, val allocationBytes: Long, internal val image: Any,
)

internal interface BackgroundPixelSurface {
    val image: Any
    val allocationBytes: Long
    fun row(y: Int, argb: IntArray)
    fun discardUnpublished()
}

/** Worker-thread-only packing/ownership. Published Bitmaps are never recycled or rewritten. */
internal class BackgroundBitmapAdapter(
    private val factory: () -> BackgroundPixelSurface = { AndroidBackgroundSurface() },
    private val limitBytes: Long = 3L * BACKGROUND_RGBA_BYTES,
) {
    private val published = mutableMapOf<BackgroundTarget, BackgroundImageHandle>()
    private val retired = ArrayList<Pair<WeakReference<Any>, Long>>()
    private var staging: BackgroundPixelSurface? = null
    private var owner: Long? = null

    private fun owned() {
        val current = Thread.currentThread().id
        if (owner == null) owner = current
        check(owner == current) { "Bitmap adapter is thread-confined" }
        retired.removeAll { it.first.get() == null }
    }

    val trackedBytes: Long get() {
        owned()
        return published.values.distinctBy { it.image }.sumOf { it.allocationBytes } +
            retired.sumOf { it.second } + (staging?.allocationBytes ?: 0)
    }

    fun make(rgba: ByteBuffer, identity: String, current: () -> Boolean): BackgroundImageHandle? {
        owned()
        require(rgba.remaining() == BACKGROUND_RGBA_BYTES)
        check(staging == null)
        if (trackedBytes + BACKGROUND_RGBA_BYTES > limitBytes) throw IllegalStateException("Retained bitmap allocation budget unavailable")
        if (!current()) return null
        val surface = factory()
        staging = surface
        try {
            if (trackedBytes > limitBytes) throw IllegalStateException("Platform bitmap exceeded allocation budget")
            val row = IntArray(BACKGROUND_WIDTH)
            val input = rgba.duplicate()
            for (y in 0 until BACKGROUND_HEIGHT) {
                if (!current()) { discard(); return null }
                packRow(input, row)
                surface.row(y, row)
            }
            if (!current()) { discard(); return null }
            return BackgroundImageHandle(identity, surface.allocationBytes, surface.image)
        } catch (failure: Throwable) { discard(); throw failure }
    }

    fun adopt(target: BackgroundTarget, handle: BackgroundImageHandle) {
        owned()
        check(staging?.image === handle.image)
        staging = null
        retire(published.put(target, handle))
    }

    fun promoteCandidate(): BackgroundImageHandle? {
        owned()
        val handle = published.remove(BackgroundTarget.Candidate) ?: return null
        retire(published.put(BackgroundTarget.Selected, handle))
        return handle
    }

    fun drop(target: BackgroundTarget) { owned(); retire(published.remove(target)) }
    fun discard() { owned(); staging?.discardUnpublished(); staging = null }
    private fun retire(handle: BackgroundImageHandle?) {
        if (handle != null && published.values.none { it.image === handle.image }) retired.add(WeakReference(handle.image) to handle.allocationBytes)
    }

    companion object {
        /** Semantic ARGB packing, independent of native Bitmap byte order or premultiplication. */
        internal fun packRow(input: ByteBuffer, output: IntArray) {
            require(input.remaining() >= output.size * 4)
            for (i in output.indices) {
                val r = input.get().toInt() and 255; val g = input.get().toInt() and 255
                val b = input.get().toInt() and 255; val a = input.get().toInt() and 255
                require(a == 255) { "Nonopaque canonical pixels" }
                output[i] = (a shl 24) or (r shl 16) or (g shl 8) or b
            }
        }
    }
}

private class AndroidBackgroundSurface : BackgroundPixelSurface {
    private val bitmap = Bitmap.createBitmap(BACKGROUND_WIDTH, BACKGROUND_HEIGHT, Bitmap.Config.ARGB_8888, false, ColorSpace.get(ColorSpace.Named.SRGB))
    override val image: Any get() = bitmap
    override val allocationBytes: Long get() = bitmap.allocationByteCount.toLong()
    override fun row(y: Int, argb: IntArray) { bitmap.setPixels(argb, 0, BACKGROUND_WIDTH, 0, y, BACKGROUND_WIDTH, 1) }
    override fun discardUnpublished() { bitmap.recycle() }
}
