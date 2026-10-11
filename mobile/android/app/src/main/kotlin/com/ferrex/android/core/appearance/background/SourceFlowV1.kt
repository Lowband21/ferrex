package com.ferrex.android.core.appearance.background

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest

/** Checked signed64 arithmetic, rounding at each named operation in the frozen spec. */
internal object BackgroundFixed {
    const val Q = 65536L
    fun add(a: Long, b: Long): Long = checked { Math.addExact(a, b) }
    fun sub(a: Long, b: Long): Long = checked { Math.subtractExact(a, b) }
    fun mul(a: Long, b: Long): Long = checked { Math.multiplyExact(a, b) }
    fun abs(a: Long): Long = if (a < 0) sub(0, a) else a

    fun rd(n: Long, d: Long): Long {
        if (d <= 0) backgroundFail(BackgroundError.ArithmeticRange, "Rounding divisor must be positive")
        val quotient = n / d
        val remainder = n % d
        val magnitude = if (remainder < 0) -remainder else remainder // abs(remainder) < d; MIN cannot occur.
        val otherHalf = d - magnitude
        return if (magnitude > otherHalf || (magnitude == otherHalf && quotient % 2L != 0L)) {
            add(quotient, if (n < 0) -1 else 1)
        } else quotient
    }

    fun qm(a: Long, b: Long): Long = rd(mul(a, b), Q)
    fun qd(a: Long, b: Long): Long = rd(mul(a, Q), b)
    fun md(a: Long, b: Long, d: Long): Long = rd(mul(a, b), d)
    fun lerp(a: Long, b: Long, f: Long): Long = add(a, qm(sub(b, a), f))

    private inline fun checked(operation: () -> Long): Long = try { operation() } catch (_: ArithmeticException) {
        backgroundFail(BackgroundError.ArithmeticRange, "Background signed64 overflow")
    }
}

data class FlowCheckpoint(val label: String, val sha256: String, val probes: List<List<Long>>)

/**
 * Mutable pixel owner confined to one caller thread, including all material jobs borrowing it.
 * Borrow counters and consuming extraction are not synchronized. A worker must keep this owner,
 * its views, and borrow/release/take operations on the same thread; read-only views do not make
 * owner lifecycle operations thread-safe. Close abandoned material jobs before consuming pixels.
 */
class TransportedSource internal constructor(
    val recipe: StructureRecipe,
    private var pixels: ByteArray?,
    val sha256: String,
    val checkpoints: List<FlowCheckpoint>,
) {
    private var materialReaders = 0
    internal fun bytes(): ByteArray = pixels ?: backgroundFail(BackgroundError.InvalidState, "Transported pixels were consumed")
    internal fun retainPixels(): ByteArray = bytes().also { materialReaders++ }
    internal fun releasePixels() { check(materialReaders > 0); materialReaders-- }
    fun rgba(): ByteBuffer = ByteBuffer.wrap(bytes()).asReadOnlyBuffer()
    fun takeRgba(): ByteArray {
        if (materialReaders != 0) backgroundFail(BackgroundError.InvalidState, "Material job still borrows transported pixels")
        return bytes().also { pixels = null }
    }

    companion object {
        fun restore(recipe: StructureRecipe, rgba: ByteArray, expectedSha256: String): TransportedSource {
            recipe.validate()
            if (rgba.size != BACKGROUND_RGBA_BYTES) backgroundFail(BackgroundError.SourceMismatch, "Invalid RGBA dimensions")
            val owned = rgba.copyOf()
            validateBackgroundRgba(owned)
            val hash = backgroundSha256(owned)
            if (hash != expectedSha256) backgroundFail(BackgroundError.SourceMismatch, "Saved transported hash does not match")
            return TransportedSource(recipe, owned, hash, emptyList())
        }
    }
}

/** Pure row-stepped flow. Callers own scheduling/cancellation between advances. */
object SourceFlowV1 {
    internal const val W = 256
    internal const val H = 144
    internal const val CELLS = W * H
    const val TOTAL_ROWS = 47680

    fun newJob(recipe: StructureRecipe, source: CanonicalSource, tables: BackgroundTables): StructureJob =
        StructureJob(recipe, source, tables)

    /**
     * Mutable job confined to one caller thread; advance/finish/progress access is not thread-safe.
     * Pending counters measure global completed work out of TOTAL_ROWS, while stage identifies the
     * next row's phase. Scheduling or transfer to another owner must prevent concurrent access.
     */
    class StructureJob internal constructor(
        val recipe: StructureRecipe,
        private var source: CanonicalSource?,
        private val tables: BackgroundTables,
    ) {
        private var u: LongArray
        private var v: LongArray
        private var nu: LongArray
        private var nv: LongArray
        private var div: LongArray
        private var pressure: LongArray
        private var nextPressure: LongArray
        private var dx: LongArray
        private var dy: LongArray
        private var nextDx: LongArray
        private var nextDy: LongArray
        private var output: ByteArray?
        private val vortices = LongArray(15 * 4)
        private val checkpointRow = ByteBuffer.allocate(W * 4 * 8).order(ByteOrder.LITTLE_ENDIAN)
        private var checkpointHasher = MessageDigest.getInstance("SHA-256")
        private val outputHasher = MessageDigest.getInstance("SHA-256")
        private val checkpoints = ArrayList<FlowCheckpoint>(3)
        private var stage = BackgroundStage.Initialize
        private var row = 0
        private var pressurePass = 0
        private var completedSteps = 0
        private var peak = 7L
        private var complete = false
        private var failed = false
        private var finished = false
        private var outputHash: String? = null
        var processedRows: Int = 0
            private set

        /** Array payload owned by this job; borrowed source/tables and JVM overhead are separate. */
        val ownedBufferBytes: Long get() =
            (u.size.toLong() + v.size + nu.size + nv.size + div.size + pressure.size + nextPressure.size +
                dx.size + dy.size + nextDx.size + nextDy.size + vortices.size) * 8 +
                (output?.size ?: 0) + checkpointRow.capacity()

        init {
            recipe.validate()
            u = longBuffer(); v = longBuffer(); nu = longBuffer(); nv = longBuffer(); div = longBuffer()
            pressure = longBuffer(); nextPressure = longBuffer(); dx = longBuffer(); dy = longBuffer()
            nextDx = longBuffer(); nextDy = longBuffer(); output = byteBuffer()
            var random = recipe.seedValue()
            fun draw(): Long {
                random = (1664525L * random + 1013904223L) and 0xffff_ffffL // The only wrapping operation.
                return random ushr 16
            }
            for (i in 0 until 15) {
                vortices[i * 4] = draw() * W
                vortices[i * 4 + 1] = draw() * H
                vortices[i * 4 + 2] = BackgroundFixed.md(draw() - BackgroundFixed.Q / 2, 17, 10)
                vortices[i * 4 + 3] = 16 * BackgroundFixed.Q + 40 * draw()
            }
        }

        fun advance(maxRows: Int): BackgroundProgress {
            if (failed || finished) backgroundFail(BackgroundError.InvalidState, "Background job is terminal")
            if (maxRows <= 0) {
                failed = true
                backgroundFail(BackgroundError.InvalidState, "Advance requires a positive row budget")
            }
            if (complete) return BackgroundProgress.Complete
            try {
                var remaining = maxRows
                while (remaining > 0 && !complete) {
                    processRow()
                    row++
                    processedRows++
                    remaining--
                    if (row == stageRows()) transition()
                }
                return if (complete) BackgroundProgress.Complete else BackgroundProgress.Pending(stage, processedRows, TOTAL_ROWS)
            } catch (failure: RuntimeException) {
                failed = true
                throw failure
            }
        }

        fun finish(): TransportedSource {
            if (!complete || failed || finished) {
                failed = true
                backgroundFail(BackgroundError.InvalidState, "Background job is not complete")
            }
            val result = TransportedSource(recipe, output!!, outputHash!!, checkpoints.toList())
            output = null
            source = null
            u = EMPTY; v = EMPTY; nu = EMPTY; nv = EMPTY; div = EMPTY; pressure = EMPTY; nextPressure = EMPTY
            dx = EMPTY; dy = EMPTY; nextDx = EMPTY; nextDy = EMPTY
            finished = true
            return result
        }

        private fun stageRows(): Int = if (stage == BackgroundStage.Transport) BACKGROUND_HEIGHT else H

        private fun transition() {
            row = 0
            when (stage) {
                BackgroundStage.Initialize -> stage = BackgroundStage.Checkpoint
                BackgroundStage.AdvectVelocity -> {
                    val oldU = u; u = nu; nu = oldU
                    val oldV = v; v = nv; nv = oldV
                    stage = BackgroundStage.Divergence
                }
                BackgroundStage.Divergence -> { pressurePass = 0; stage = BackgroundStage.Pressure }
                BackgroundStage.Pressure -> {
                    val old = pressure; pressure = nextPressure; nextPressure = old
                    pressurePass++
                    if (pressurePass == 12) stage = BackgroundStage.Project
                }
                BackgroundStage.Project -> stage = BackgroundStage.Displacement
                BackgroundStage.Displacement -> {
                    val oldDx = dx; dx = nextDx; nextDx = oldDx
                    val oldDy = dy; dy = nextDy; nextDy = oldDy
                    completedSteps++
                    stage = if (completedSteps == 1 || completedSteps == 20) BackgroundStage.Checkpoint else BackgroundStage.AdvectVelocity
                }
                BackgroundStage.Checkpoint -> {
                    val probes = intArrayOf(0, 1, 72 * W + 128, 143 * W + 255).map { listOf(u[it], v[it], dx[it], dy[it]) }
                    checkpoints.add(FlowCheckpoint(if (completedSteps == 0) "initialized" else "step-$completedSteps",
                        backgroundHex(checkpointHasher.digest()), probes))
                    checkpointHasher = MessageDigest.getInstance("SHA-256")
                    stage = if (completedSteps == 20) BackgroundStage.Transport else BackgroundStage.AdvectVelocity
                }
                BackgroundStage.Transport -> { outputHash = backgroundHex(outputHasher.digest()); complete = true }
                BackgroundStage.Material -> backgroundFail(BackgroundError.InvalidState, "Invalid structure stage")
            }
        }

        private fun processRow() {
            when (stage) {
                BackgroundStage.Initialize -> initializeRow()
                BackgroundStage.AdvectVelocity -> for (x in 0 until W) {
                    val i = row * W + x
                    val tx = BackgroundFixed.sub(x * BackgroundFixed.Q, BackgroundFixed.qm(u[i], 16384))
                    val ty = BackgroundFixed.sub(row * BackgroundFixed.Q, BackgroundFixed.qm(v[i], 16384))
                    nu[i] = BackgroundFixed.qm(sample(u, tx, ty), 65339)
                    nv[i] = BackgroundFixed.qm(sample(v, tx, ty), 65339)
                }
                BackgroundStage.Divergence -> for (x in 0 until W) {
                    val i = row * W + x
                    div[i] = BackgroundFixed.rd(BackgroundFixed.add(
                        BackgroundFixed.sub(u[row * W + (x + 1) % W], u[row * W + (x + W - 1) % W]),
                        BackgroundFixed.sub(v[((row + 1) % H) * W + x], v[((row + H - 1) % H) * W + x]),
                    ), 2)
                    pressure[i] = 0; nextPressure[i] = 0
                }
                BackgroundStage.Pressure -> for (x in 0 until W) {
                    val i = row * W + x
                    val sum = BackgroundFixed.add(BackgroundFixed.add(BackgroundFixed.add(
                        pressure[row * W + (x + 1) % W], pressure[row * W + (x + W - 1) % W]),
                        pressure[((row + 1) % H) * W + x]), pressure[((row + H - 1) % H) * W + x])
                    nextPressure[i] = BackgroundFixed.rd(BackgroundFixed.sub(sum, div[i]), 4)
                }
                BackgroundStage.Project -> for (x in 0 until W) {
                    val i = row * W + x
                    u[i] = BackgroundFixed.sub(u[i], BackgroundFixed.rd(BackgroundFixed.sub(
                        pressure[row * W + (x + 1) % W], pressure[row * W + (x + W - 1) % W]), 2))
                    v[i] = BackgroundFixed.sub(v[i], BackgroundFixed.rd(BackgroundFixed.sub(
                        pressure[((row + 1) % H) * W + x], pressure[((row + H - 1) % H) * W + x]), 2))
                }
                BackgroundStage.Displacement -> for (x in 0 until W) {
                    val i = row * W + x
                    val vx = BackgroundFixed.qm(u[i], 16384); val vy = BackgroundFixed.qm(v[i], 16384)
                    val tx = BackgroundFixed.sub(x * BackgroundFixed.Q, vx); val ty = BackgroundFixed.sub(row * BackgroundFixed.Q, vy)
                    nextDx[i] = BackgroundFixed.add(sample(dx, tx, ty), vx)
                    nextDy[i] = BackgroundFixed.add(sample(dy, tx, ty), vy)
                }
                BackgroundStage.Checkpoint -> {
                    checkpointRow.clear()
                    for (x in 0 until W) {
                        val i = row * W + x
                        checkpointRow.putLong(u[i]).putLong(v[i]).putLong(dx[i]).putLong(dy[i])
                        if (completedSteps == 20) peak = maxOf(peak, BackgroundFixed.abs(dx[i]), BackgroundFixed.abs(dy[i]))
                    }
                    checkpointHasher.update(checkpointRow.array())
                }
                BackgroundStage.Transport -> transportRow()
                BackgroundStage.Material -> backgroundFail(BackgroundError.InvalidState, "Invalid structure stage")
            }
        }

        private fun initializeRow() {
            for (x in 0 until W) {
                var vx = 0L; var vy = 0L
                for (j in 0 until 15) {
                    val rx = BackgroundFixed.sub(x * BackgroundFixed.Q, vortices[j * 4])
                    val ry = BackgroundFixed.sub(row * BackgroundFixed.Q, vortices[j * 4 + 1])
                    val distance = BackgroundFixed.add(BackgroundFixed.qm(rx, rx), BackgroundFixed.qm(ry, ry))
                    val radius = vortices[j * 4 + 3]
                    val e = tables.exponential(BackgroundFixed.qd(distance, BackgroundFixed.qm(radius, radius)))
                    val strength = vortices[j * 4 + 2]
                    vx = BackgroundFixed.sub(vx, BackgroundFixed.qm(BackgroundFixed.qm(BackgroundFixed.qm(ry, e), strength), 1638))
                    vy = BackgroundFixed.add(vy, BackgroundFixed.qm(BackgroundFixed.qm(BackgroundFixed.qm(rx, e), strength), 1638))
                }
                u[row * W + x] = vx; v[row * W + x] = vy
            }
        }

        private fun transportRow() {
            val pixels = source!!.bytes
            val result = output!!
            val fy = BackgroundFixed.md(row.toLong(), H * BackgroundFixed.Q, BACKGROUND_HEIGHT.toLong())
            for (x in 0 until BACKGROUND_WIDTH) {
                val fx = BackgroundFixed.md(x.toLong(), W * BackgroundFixed.Q, BACKGROUND_WIDTH.toLong())
                val taper = tables.taper(x, row)
                val sx = BackgroundFixed.sub(x * BackgroundFixed.Q, BackgroundFixed.qm(
                    BackgroundFixed.qm(BackgroundFixed.qd(sample(dx, fx, fy), peak), 16 * BackgroundFixed.Q), taper))
                    .coerceIn(0, (BACKGROUND_WIDTH - 1) * BackgroundFixed.Q)
                val sy = BackgroundFixed.sub(row * BackgroundFixed.Q, BackgroundFixed.qm(
                    BackgroundFixed.qm(BackgroundFixed.qd(sample(dy, fx, fy), peak), 16 * BackgroundFixed.Q), taper))
                    .coerceIn(0, (BACKGROUND_HEIGHT - 1) * BackgroundFixed.Q)
                val ix = (sx / BackgroundFixed.Q).toInt(); val iy = (sy / BackgroundFixed.Q).toInt()
                val nx = minOf(ix + 1, BACKGROUND_WIDTH - 1); val ny = minOf(iy + 1, BACKGROUND_HEIGHT - 1)
                val fractionX = sx % BackgroundFixed.Q; val fractionY = sy % BackgroundFixed.Q
                val offset = (row * BACKGROUND_WIDTH + x) * 4
                for (channel in 0..2) {
                    fun pixel(px: Int, py: Int) = (pixels[(py * BACKGROUND_WIDTH + px) * 4 + channel].toInt() and 255) * BackgroundFixed.Q
                    val upper = BackgroundFixed.lerp(pixel(ix, iy), pixel(nx, iy), fractionX)
                    val lower = BackgroundFixed.lerp(pixel(ix, ny), pixel(nx, ny), fractionX)
                    result[offset + channel] = BackgroundFixed.rd(BackgroundFixed.lerp(upper, lower, fractionY), BackgroundFixed.Q).coerceIn(0, 255).toByte()
                }
                result[offset + 3] = -1
            }
            outputHasher.update(result, row * BACKGROUND_WIDTH * 4, BACKGROUND_WIDTH * 4)
        }
    }

    internal fun sample(plane: LongArray, x: Long, y: Long): Long {
        val wrappedX = Math.floorMod(x, W * BackgroundFixed.Q); val wrappedY = Math.floorMod(y, H * BackgroundFixed.Q)
        val ix = (wrappedX / BackgroundFixed.Q).toInt(); val iy = (wrappedY / BackgroundFixed.Q).toInt()
        val nx = (ix + 1) % W; val ny = (iy + 1) % H
        val fractionX = wrappedX % BackgroundFixed.Q; val fractionY = wrappedY % BackgroundFixed.Q
        val upper = BackgroundFixed.lerp(plane[iy * W + ix], plane[iy * W + nx], fractionX)
        val lower = BackgroundFixed.lerp(plane[ny * W + ix], plane[ny * W + nx], fractionX)
        return BackgroundFixed.lerp(upper, lower, fractionY)
    }

    private val EMPTY = LongArray(0)
    private fun longBuffer(): LongArray = try { LongArray(CELLS) } catch (_: OutOfMemoryError) {
        backgroundFail(BackgroundError.Allocation, "Cannot allocate flow buffer")
    }
    internal fun byteBuffer(): ByteArray = try { ByteArray(BACKGROUND_RGBA_BYTES) } catch (_: OutOfMemoryError) {
        backgroundFail(BackgroundError.Allocation, "Cannot allocate background pixels")
    }
}
