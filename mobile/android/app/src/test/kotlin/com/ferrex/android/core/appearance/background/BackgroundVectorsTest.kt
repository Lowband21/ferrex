package com.ferrex.android.core.appearance.background

import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ReadOnlyBufferException
import java.nio.ByteBuffer

class BackgroundVectorsTest {
    private fun resource(name: String): ByteArray = requireNotNull(javaClass.classLoader!!.getResourceAsStream("source-flow-fixed-v1/$name")) {
        "Missing declared shared background resource: $name"
    }.use { it.readBytes() }

    private fun rejects(error: BackgroundError, operation: () -> Unit) {
        try { operation(); fail("Expected $error") } catch (failure: BackgroundGenerationException) { assertEquals(error, failure.error) }
    }

    @Test fun recipesRejectUnsupportedOrNoncanonicalInputs() {
        val valid = """{"schema":1,"structure":{"algorithm":"ferrex-source-flow-fixed-v1","seed":"00019919","source_rgba_sha256":"$BACKGROUND_SOURCE_SHA256"},"material":{"algorithm":"ferrex-source-chroma-fixed-v1","hue_turn_u16":0}}"""
        assertEquals(BackgroundRecipe.create(104729), BackgroundRecipe.decode(valid))
        for ((before, after) in listOf("\"schema\":1" to "\"schema\":2", "00019919" to "0001991A",
            "00019919" to "19919", "\"hue_turn_u16\":0" to "\"hue_turn_u16\":65536",
            "\"hue_turn_u16\":0" to "\"hue_turn_u16\":-1", "source-flow-fixed-v1" to "source-flow-fixed-v2",
            "source-chroma-fixed-v1" to "source-chroma-fixed-v2")) {
            rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace(before, after)) }
        }
        rejects(BackgroundError.SourceMismatch) { BackgroundRecipe.decode(valid.replace(BACKGROUND_SOURCE_SHA256, "0".repeat(64))) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"schema\":1", "\"extra\":0,\"schema\":1")) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"seed\":", "\"extra\":0,\"seed\":")) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"hue_turn_u16\":", "\"extra\":0,\"hue_turn_u16\":")) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.create(-1) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.create(0x1_0000_0000L) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"schema\":1", "\"schema\":\"1\"")) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"seed\":\"00019919\"", "\"seed\":12345678")) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"schema\":1", "\"schema\":1,\"schema\":1")) }
        rejects(BackgroundError.InvalidRecipe) { BackgroundRecipe.decode(valid.replace("\"seed\":\"00019919\"", "\"seed\":\"00019919\",\"seed\":\"00019919\"")) }
        val reordered = """ { "material": {"hue_turn_u16":0,"algorithm":"ferrex-source-chroma-fixed-v1"}, "structure":{"source_rgba_sha256":"$BACKGROUND_SOURCE_SHA256","seed":"00019919","algorithm":"ferrex-source-flow-fixed-v1"},"schema":1 } """
        assertEquals(valid, BackgroundRecipe.decode(reordered).canonicalJson())
        // Independently computed from the frozen canonical envelope with Python hashlib.
        assertEquals("394967473e292ba44886cd4b60f7076db0d1d3a422071e10dce5da83e2f59af0", BackgroundRecipe.decode(valid).identitySha256())
        assertEquals(BackgroundRecipe.decode(valid).identitySha256(), BackgroundRecipe.decode(reordered).identitySha256())
        val recolored = BackgroundRecipe.create(104729, 14564)
        assertEquals(BackgroundRecipe.create(104729).structure.identitySha256(), recolored.structure.identitySha256())
        assertNotEquals(BackgroundRecipe.create(104729).identitySha256(), recolored.identitySha256())
        assertEquals(0xffff_ffffL, StructureRecipe.create(0xffff_ffffL).seedValue())
    }

    @Test fun checkedRoundingAndPeriodicSamplingRespectSignedEdges() {
        for ((numerator, denominator, expected) in listOf(
            Triple(1L, 2L, 0L), Triple(3L, 2L, 2L), Triple(5L, 2L, 2L), Triple(-1L, 2L, 0L),
            Triple(-3L, 2L, -2L), Triple(-5L, 2L, -2L), Triple(Long.MIN_VALUE, 1L, Long.MIN_VALUE),
            Triple(Long.MIN_VALUE, 3L, -3074457345618258603L), Triple(Long.MAX_VALUE, Long.MAX_VALUE, 1L),
        )) assertEquals(expected, BackgroundFixed.rd(numerator, denominator))
        rejects(BackgroundError.ArithmeticRange) { BackgroundFixed.rd(1, 0) }
        rejects(BackgroundError.ArithmeticRange) { BackgroundFixed.rd(1, -1) }
        rejects(BackgroundError.ArithmeticRange) { BackgroundFixed.md(Long.MAX_VALUE, 2, 2) }
        rejects(BackgroundError.ArithmeticRange) { BackgroundFixed.qd(Long.MIN_VALUE, 1) }
        rejects(BackgroundError.ArithmeticRange) { BackgroundFixed.sub(Long.MIN_VALUE, 1) }
        val plane = LongArray(SourceFlowV1.CELLS)
        plane[1] = BackgroundFixed.Q; plane[256] = 2 * BackgroundFixed.Q; plane[257] = 3 * BackgroundFixed.Q
        plane[255] = 2 * BackgroundFixed.Q
        assertEquals(3 * BackgroundFixed.Q / 2, SourceFlowV1.sample(plane, BackgroundFixed.Q / 2, BackgroundFixed.Q / 2))
        assertEquals(BackgroundFixed.Q, SourceFlowV1.sample(plane, -BackgroundFixed.Q / 2, 0))
        assertEquals(BackgroundFixed.Q / 2, SourceFlowV1.sample(plane, 256 * BackgroundFixed.Q + BackgroundFixed.Q / 2, 0))
    }

    @Test fun frozenAssetsMatchManifestAndCannotBeMutatedThroughInputs() {
        val manifest = Json.parseToJsonElement(resource("manifest.json").decodeToString()).jsonObject
        for ((name, spec) in manifest.getValue("files").jsonObject) {
            val bytes = resource(name)
            assertEquals(spec.jsonObject.getValue("bytes").jsonPrimitive.int, bytes.size)
            assertEquals(spec.jsonObject.getValue("sha256").jsonPrimitive.content, backgroundSha256(bytes))
        }
        val exp = resource("exp-q16.u32le")
        val tables = BackgroundTables.fromBytes(exp, resource("taper-x-q16.u32le"), resource("taper-y-q16.u32le"), resource("trig-q30.i32le"))
        exp[0] = 1
        assertEquals(BackgroundFixed.Q, tables.exponential(0))
        rejects(BackgroundError.SourceMismatch) { BackgroundTables.fromBytes(exp, resource("taper-x-q16.u32le"), resource("taper-y-q16.u32le"), resource("trig-q30.i32le")) }
        assertEquals(0L, tables.exponential(16 * BackgroundFixed.Q))
        rejects(BackgroundError.ArithmeticRange) { tables.exponential(-1) }
        assertEquals(0L, tables.taper(0, 500)); assertEquals(0L, tables.taper(1535, 500))
        val pixels = resource("source.rgba")
        val source = CanonicalSource.fromRgba(pixels)
        val first = source.rgba().get(0)
        pixels[0] = (pixels[0].toInt() xor 1).toByte()
        assertEquals(first, source.rgba().get(0))
        rejects(BackgroundError.SourceMismatch) { CanonicalSource.fromRgba(pixels) }
        rejects(BackgroundError.SourceMismatch) { CanonicalSource.fromRgba(ByteArray(4)) }
        pixels[3] = 0
        rejects(BackgroundError.SourceMismatch) { CanonicalSource.fromRgba(pixels) }
        try { source.rgba().put(0, 0); fail("Expected read-only source") } catch (_: ReadOnlyBufferException) { }
    }

    @Test fun rowChunksProduceIdenticalStructureAndBothMaterialVariants() {
        val tables = tables()
        val source = CanonicalSource.fromRgba(resource("source.rgba"))
        val first = structure(104729, 1, source, tables)
        val second = structure(104729, 144, source, tables)
        assertEquals(first.sha256, second.sha256)
        assertEquals(first.checkpoints, second.checkpoints)
        val originalHash = first.sha256
        for (hue in intArrayOf(0, 14564, 27307)) {
            val a = material(first, hue, 1, tables)
            val b = material(second, hue, 144, tables)
            assertEquals(a.normalSha256, b.normalSha256)
            assertEquals(a.reducedSha256, b.reducedSha256)
            assertNotEquals(a.normalSha256, a.reducedSha256)
        }
        assertEquals(originalHash, backgroundSha256(first.takeRgba()))
        rejects(BackgroundError.InvalidState) { first.rgba() }
        val unfinished = SourceFlowV1.newJob(StructureRecipe.create(0), source, tables)
        rejects(BackgroundError.InvalidState) { unfinished.finish() }
        rejects(BackgroundError.InvalidState) { unfinished.advance(1) }
        val invalidAdvance = SourceFlowV1.newJob(StructureRecipe.create(0), source, tables)
        rejects(BackgroundError.InvalidState) { invalidAdvance.advance(0) }
        rejects(BackgroundError.InvalidState) { invalidAdvance.advance(1) }
        val restored = TransportedSource.restore(second.recipe, second.takeRgba(), second.sha256)
        rejects(BackgroundError.SourceMismatch) { TransportedSource.restore(restored.recipe, ByteArray(BACKGROUND_RGBA_BYTES) { -1 }, "0".repeat(64)) }
        val badMaterial = BackgroundMaterial.newJob(restored, MaterialRecipe.create(0), tables)
        rejects(BackgroundError.InvalidState) { restored.takeRgba() }
        rejects(BackgroundError.InvalidState) { badMaterial.advance(-1) }
        rejects(BackgroundError.InvalidState) { badMaterial.finish() }
        assertEquals(restored.sha256, backgroundSha256(restored.takeRgba())) // Failure released the borrow.
    }

    @Test fun structureProgressRemainsGlobalAcrossPassesStagesAndCompletion() {
        val source = CanonicalSource.fromRgba(resource("source.rgba"))
        val job = SourceFlowV1.newJob(StructureRecipe.create(104729), source, tables())
        var expectedRows = 0
        val stages = mutableSetOf<BackgroundStage>()
        fun advance(budget: Int): BackgroundProgress {
            val before = expectedRows
            expectedRows += minOf(budget, SourceFlowV1.TOTAL_ROWS - expectedRows)
            val progress = job.advance(budget)
            assertEquals(expectedRows, job.processedRows)
            assertTrue(expectedRows - before in 1..budget)
            when (progress) {
                is BackgroundProgress.Pending -> {
                    assertEquals(expectedRows, progress.completedRows)
                    assertEquals(SourceFlowV1.TOTAL_ROWS, progress.totalRows)
                    assertTrue(progress.completedRows > before)
                    assertTrue(progress.completedRows < progress.totalRows)
                    stages.add(progress.stage)
                }
                BackgroundProgress.Complete -> assertEquals(SourceFlowV1.TOTAL_ROWS, expectedRows)
            }
            return progress
        }
        assertEquals(BackgroundStage.Initialize, (advance(1) as BackgroundProgress.Pending).stage)
        assertEquals(BackgroundStage.Checkpoint, (advance(143) as BackgroundProgress.Pending).stage)
        assertEquals(BackgroundStage.AdvectVelocity, (advance(144) as BackgroundProgress.Pending).stage)
        assertEquals(BackgroundStage.Divergence, (advance(144) as BackgroundProgress.Pending).stage)
        assertEquals(BackgroundStage.Pressure, (advance(144) as BackgroundProgress.Pending).stage)
        for (pass in 1..12) {
            val progress = advance(144) as BackgroundProgress.Pending
            assertEquals(576 + pass * 144, progress.completedRows)
            assertEquals(if (pass == 12) BackgroundStage.Project else BackgroundStage.Pressure, progress.stage)
        }
        val budgets = intArrayOf(1, 143, 17, 127)
        var call = 0
        while (expectedRows < SourceFlowV1.TOTAL_ROWS) advance(budgets[call++ % budgets.size])
        assertEquals(BackgroundStage.entries.toSet() - BackgroundStage.Material, stages)
        assertEquals(BackgroundProgress.Complete, job.advance(144))
        assertEquals(SourceFlowV1.TOTAL_ROWS, job.processedRows)
        job.finish()
    }

    @Test fun independentKotlinMatchesAllSharedRustDecodedAndCheckpointVectors() {
        val fixture = Json.parseToJsonElement(resource("vectors.json").decodeToString()).jsonObject
        assertEquals(1, fixture.getValue("schema").jsonPrimitive.int)
        assertEquals(BACKGROUND_SOURCE_SHA256, fixture.getValue("canonical_source_sha256").jsonPrimitive.content)
        val source = CanonicalSource.fromRgba(resource("source.rgba"))
        val tables = tables()
        val cases = fixture.getValue("cases").jsonArray
        assertEquals(6, cases.size)
        for (entry in cases) {
            val case = entry.jsonObject
            val recipe = Json.decodeFromString<StructureRecipe>(case.getValue("recipe").toString())
            assertEquals(case.getValue("identity_sha256").jsonPrimitive.content, recipe.identitySha256())
            val transported = structure(recipe.seedValue(), 144, source, tables)
            assertEquals(case.getValue("transported_sha256").jsonPrimitive.content, transported.sha256)
            assertRows(case.getValue("transported_rows").jsonArray, transported.rgba())
            val checkpoints = case.getValue("checkpoints").jsonArray
            assertEquals(checkpoints.size, transported.checkpoints.size)
            for ((expected, actual) in checkpoints.zip(transported.checkpoints)) {
                val checkpoint = expected.jsonObject
                assertEquals(checkpoint.getValue("label").jsonPrimitive.content, actual.label)
                assertEquals(checkpoint.getValue("sha256").jsonPrimitive.content, actual.sha256)
                assertEquals(checkpoint.getValue("probes").jsonArray.map { it.jsonArray.map { value -> value.jsonPrimitive.long } }, actual.probes)
            }
            val materials = case.getValue("materials").jsonArray
            assertEquals(3, materials.size)
            for (item in materials) {
                val expected = item.jsonObject
                val materialRecipe = Json.decodeFromString<MaterialRecipe>(expected.getValue("recipe").toString())
                assertEquals(expected.getValue("identity_sha256").jsonPrimitive.content, materialRecipe.identitySha256())
                val actual = material(transported, materialRecipe.hueTurnU16, 144, tables)
                assertEquals(expected.getValue("normal_sha256").jsonPrimitive.content, actual.normalSha256)
                assertEquals(expected.getValue("reduced_sha256").jsonPrimitive.content, actual.reducedSha256)
                assertRows(expected.getValue("normal_rows").jsonArray, actual.normalRgba())
                assertRows(expected.getValue("reduced_rows").jsonArray, actual.reducedRgba())
            }
        }
    }

    private fun assertRows(rows: JsonArray, pixels: ByteBuffer) {
        for (entry in rows) {
            val row = entry.jsonObject
            val offset = (row.getValue("y").jsonPrimitive.int * BACKGROUND_WIDTH + row.getValue("x").jsonPrimitive.int) * 4
            val length = row.getValue("pixels").jsonPrimitive.int * 4
            val hex = row.getValue("rgba_hex").jsonPrimitive.content
            assertEquals(length * 2, hex.length)
            for (i in 0 until length) assertEquals("slice byte ${offset + i}", hex.substring(i * 2, i * 2 + 2).toInt(16), pixels.get(offset + i).toInt() and 255)
        }
    }

    private fun tables() = BackgroundTables.fromBytes(resource("exp-q16.u32le"), resource("taper-x-q16.u32le"), resource("taper-y-q16.u32le"), resource("trig-q30.i32le"))

    private fun structure(seed: Long, chunk: Int, source: CanonicalSource, tables: BackgroundTables): TransportedSource {
        val start = System.nanoTime()
        val allocatedBefore = hostAllocatedBytes()
        val heapBefore = usedHeapBytes()
        val job = SourceFlowV1.newJob(StructureRecipe.create(seed), source, tables)
        val payload = job.ownedBufferBytes + BACKGROUND_RGBA_BYTES + tables.retainedBytes
        assertTrue(payload < 32L * 1024 * 1024)
        var maximumAdvanceNanos = 0L
        var maximumObservedHeap = heapBefore
        do {
            val before = job.processedRows
            val advanceStart = System.nanoTime()
            val progress = job.advance(chunk)
            maximumAdvanceNanos = maxOf(maximumAdvanceNanos, System.nanoTime() - advanceStart)
            assertTrue(job.processedRows - before in 1..chunk)
            if (job.processedRows % 144 == 0) maximumObservedHeap = maxOf(maximumObservedHeap, usedHeapBytes())
        } while (progress != BackgroundProgress.Complete)
        assertEquals(SourceFlowV1.TOTAL_ROWS, job.processedRows)
        assertEquals(BackgroundProgress.Complete, job.advance(chunk))
        val result = job.finish()
        assertTrue(job.ownedBufferBytes < 16384)
        println("BACKGROUND_STRUCTURE seed=${result.recipe.seed} chunk=$chunk hash=${result.sha256} wallNanos=${System.nanoTime() - start} maxAdvanceNanos=$maximumAdvanceNanos ownedAndBorrowedPayloadBytes=$payload threadAllocatedBytes=${hostAllocatedBytes() - allocatedBefore} heapStartBytes=$heapBefore sampledHeapPeakBytes=$maximumObservedHeap checkpoints=${result.checkpoints}")
        return result
    }

    private fun material(source: TransportedSource, hue: Int, chunk: Int, tables: BackgroundTables): CanonicalBackground {
        val start = System.nanoTime()
        val allocatedBefore = hostAllocatedBytes()
        val job = BackgroundMaterial.newJob(source, MaterialRecipe.create(hue), tables)
        assertEquals(12L * 1024 * 1024, job.ownedBufferBytes)
        do {
            val before = job.processedRows
            val progress = job.advance(chunk)
            assertTrue(job.processedRows - before in 1..chunk)
        } while (progress != BackgroundProgress.Complete)
        assertEquals(BackgroundMaterial.TOTAL_ROWS, job.processedRows)
        assertEquals(BackgroundProgress.Complete, job.advance(chunk))
        val result = job.finish()
        assertEquals(0L, job.ownedBufferBytes)
        println("BACKGROUND_MATERIAL seed=${source.recipe.seed} hue=$hue chunk=$chunk normal=${result.normalSha256} reduced=${result.reducedSha256} wallNanos=${System.nanoTime() - start} threadAllocatedBytes=${hostAllocatedBytes() - allocatedBefore}")
        return result
    }

    private fun usedHeapBytes(): Long = Runtime.getRuntime().let { it.totalMemory() - it.freeMemory() }
    private fun hostAllocatedBytes(): Long = allocationMethod.invoke(allocationBean, Thread.currentThread().id) as Long

    companion object {
        // Host-only measurement, kept outside the Android kernel and its dependencies.
        private val allocationBean = Class.forName("java.lang.management.ManagementFactory").getMethod("getThreadMXBean").invoke(null)
        private val allocationMethod = Class.forName("com.sun.management.ThreadMXBean").getMethod("getThreadAllocatedBytes", Long::class.javaPrimitiveType)
    }
}
