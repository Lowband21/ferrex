package com.ferrex.android.core.appearance.background

import java.nio.ByteBuffer
import java.security.MessageDigest

/** Consuming pixel owner confined to one caller thread; extraction and views are not synchronized. */
class CanonicalBackground internal constructor(
    val material: MaterialRecipe,
    private var normalPixels: ByteArray?,
    private var reducedPixels: ByteArray?,
    val normalSha256: String,
    val reducedSha256: String,
) {
    private fun normalBytes() = normalPixels ?: backgroundFail(BackgroundError.InvalidState, "Background pixels were consumed")
    private fun reducedBytes() = reducedPixels ?: backgroundFail(BackgroundError.InvalidState, "Background pixels were consumed")
    fun normalRgba(): ByteBuffer = ByteBuffer.wrap(normalBytes()).asReadOnlyBuffer()
    fun reducedRgba(): ByteBuffer = ByteBuffer.wrap(reducedBytes()).asReadOnlyBuffer()
    fun takeRgba(): Pair<ByteArray, ByteArray> = (normalBytes() to reducedBytes()).also {
        normalPixels = null; reducedPixels = null
    }
}

/** Color operations run on already rounded transported RGB, never on source planes. */
object BackgroundMaterial {
    const val TOTAL_ROWS = BACKGROUND_HEIGHT
    fun newJob(source: TransportedSource, recipe: MaterialRecipe, tables: BackgroundTables): MaterialJob =
        MaterialJob(source, recipe, tables)

    /**
     * Confined to the same caller thread as the borrowed TransportedSource, including advance,
     * finish and close. Neither job state nor the source's mutable borrow counters are thread-safe.
     * Keep the complete borrow lifetime on that thread and close jobs abandoned before finish.
     */
    class MaterialJob internal constructor(
        source: TransportedSource,
        val recipe: MaterialRecipe,
        tables: BackgroundTables,
    ) : AutoCloseable {
        private var owner: TransportedSource? = null
        private var transported: ByteArray?
        private var normal: ByteArray?
        private var reduced: ByteArray?
        private val normalHasher = MessageDigest.getInstance("SHA-256")
        private val reducedHasher = MessageDigest.getInstance("SHA-256")
        private val sine: Long
        private val cosine: Long
        private var failed = false
        private var finished = false
        private var normalHash: String? = null
        private var reducedHash: String? = null
        var processedRows: Int = 0
            private set
        val ownedBufferBytes: Long get() = (normal?.size ?: 0).toLong() + (reduced?.size ?: 0)

        init {
            recipe.validate()
            source.bytes() // Validate ownership before allocating outputs.
            sine = tables.sine(recipe.hueTurnU16)
            cosine = tables.cosine(recipe.hueTurnU16)
            normal = SourceFlowV1.byteBuffer()
            reduced = SourceFlowV1.byteBuffer()
            transported = source.retainPixels()
            owner = source
        }

        fun advance(maxRows: Int): BackgroundProgress {
            if (failed || finished) backgroundFail(BackgroundError.InvalidState, "Material job is terminal")
            if (maxRows <= 0) {
                close()
                backgroundFail(BackgroundError.InvalidState, "Advance requires a positive row budget")
            }
            if (processedRows == TOTAL_ROWS) return BackgroundProgress.Complete
            try {
                var remaining = maxRows
                while (remaining > 0 && processedRows < TOTAL_ROWS) {
                    materialRow(processedRows)
                    processedRows++
                    remaining--
                }
                if (processedRows == TOTAL_ROWS) {
                    normalHash = backgroundHex(normalHasher.digest())
                    reducedHash = backgroundHex(reducedHasher.digest())
                    return BackgroundProgress.Complete
                }
                return BackgroundProgress.Pending(BackgroundStage.Material, processedRows, TOTAL_ROWS)
            } catch (failure: RuntimeException) {
                close()
                throw failure
            }
        }

        fun finish(): CanonicalBackground {
            if (processedRows != TOTAL_ROWS || failed || finished) {
                close()
                backgroundFail(BackgroundError.InvalidState, "Material job is not complete")
            }
            val result = CanonicalBackground(recipe, normal!!, reduced!!, normalHash!!, reducedHash!!)
            normal = null; reduced = null; transported = null
            owner?.releasePixels(); owner = null
            finished = true
            return result
        }

        /** Release the borrowed structure if a caller abandons/cancels this pure job. */
        override fun close() {
            owner?.releasePixels(); owner = null
            transported = null; normal = null; reduced = null
            if (!finished) failed = true
        }

        private fun materialRow(row: Int) {
            val input = transported!!; val normalOutput = normal!!; val reducedOutput = reduced!!
            val start = row * BACKGROUND_WIDTH * 4
            val end = start + BACKGROUND_WIDTH * 4
            var offset = start
            while (offset < end) {
                var r = (input[offset].toInt() and 255) * BackgroundFixed.Q
                var g = (input[offset + 1].toInt() and 255) * BackgroundFixed.Q
                var b = (input[offset + 2].toInt() and 255) * BackgroundFixed.Q
                if (recipe.hueTurnU16 != 0) {
                    val y = BackgroundFixed.rd(BackgroundFixed.add(BackgroundFixed.add(
                        BackgroundFixed.mul(2126, r), BackgroundFixed.mul(7152, g)), BackgroundFixed.mul(722, b)), 10000)
                    val cb = BackgroundFixed.md(BackgroundFixed.sub(b, y), 10000, 18556)
                    val cr = BackgroundFixed.md(BackgroundFixed.sub(r, y), 10000, 15748)
                    val cb2 = BackgroundFixed.sub(BackgroundFixed.md(cb, cosine, 1L shl 30), BackgroundFixed.md(cr, sine, 1L shl 30))
                    val cr2 = BackgroundFixed.add(BackgroundFixed.md(cb, sine, 1L shl 30), BackgroundFixed.md(cr, cosine, 1L shl 30))
                    r = BackgroundFixed.add(y, BackgroundFixed.md(cr2, 15748, 10000))
                    b = BackgroundFixed.add(y, BackgroundFixed.md(cb2, 18556, 10000))
                    g = BackgroundFixed.rd(BackgroundFixed.sub(BackgroundFixed.sub(
                        BackgroundFixed.mul(y, 10000), BackgroundFixed.mul(2126, r)), BackgroundFixed.mul(722, b)), 7152)
                }
                compose(r, 10, offset, normalOutput, reducedOutput)
                compose(g, 17, offset + 1, normalOutput, reducedOutput)
                compose(b, 23, offset + 2, normalOutput, reducedOutput)
                normalOutput[offset + 3] = -1; reducedOutput[offset + 3] = -1
                offset += 4
            }
            normalHasher.update(normalOutput, start, BACKGROUND_WIDTH * 4)
            reducedHasher.update(reducedOutput, start, BACKGROUND_WIDTH * 4)
        }

        private fun compose(value: Long, ink: Long, offset: Int, normal: ByteArray, reduced: ByteArray) {
            val channel = value.coerceIn(0, 255 * BackgroundFixed.Q)
            normal[offset] = BackgroundFixed.rd(BackgroundFixed.add(
                BackgroundFixed.mul(ink * BackgroundFixed.Q, 78), BackgroundFixed.mul(channel, 22)), 100 * BackgroundFixed.Q).coerceIn(0, 255).toByte()
            reduced[offset] = BackgroundFixed.rd(BackgroundFixed.add(
                BackgroundFixed.mul(ink * BackgroundFixed.Q, 92), BackgroundFixed.mul(channel, 8)), 100 * BackgroundFixed.Q).coerceIn(0, 255).toByte()
        }
    }
}
