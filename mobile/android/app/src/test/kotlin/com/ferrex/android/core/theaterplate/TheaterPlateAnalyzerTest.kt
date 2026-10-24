package com.ferrex.android.core.theaterplate

import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.UUID
import java.util.concurrent.Executors
import kotlin.math.roundToInt

class TheaterPlateAnalyzerTest {
    @Test
    fun brightDecodedBackdropGradesAsBrightAndUsesTinySamplingContract() {
        val analysis = analyze(solidBitmap(64, 36, TheaterPlateColor.rgb(240, 242, 246)))

        assertEquals(TheaterPlateGradeClass.Bright, analysis.grade.gradeClass)
        assertTrue(analysis.grade.isBright)
        assertTrue(analysis.averageLuminance > 0.9f)
        assertTrue(analysis.grade.highlightCompression > 0.7f)
        assertEquals(32, analysis.downsample.width)
        assertEquals(18, analysis.downsample.height)
        assertEquals(4, analysis.localLuma.columns)
        assertEquals(4, analysis.localLuma.rows)
        assertEquals(16, analysis.localLuma.cells.size)
    }

    @Test
    fun darkDecodedBackdropGradesAsDark() {
        val analysis = analyze(solidBitmap(64, 36, TheaterPlateColor.rgb(8, 10, 14)))

        assertEquals(TheaterPlateGradeClass.Dark, analysis.grade.gradeClass)
        assertTrue(analysis.grade.isDark)
        assertTrue(analysis.averageLuminance < 0.08f)
        assertTrue(analysis.grade.plateOpacity > 0.6f)
    }

    @Test
    fun busyDecodedBackdropGradesAsBusy() {
        val width = 64
        val height = 36
        val pixels = IntArray(width * height) { index ->
            val x = index % width
            val y = index / width
            val bright = ((x / 2) + (y / 2)) % 2 == 0
            val v = if (bright) 245 else 12
            argb(TheaterPlateColor.rgb(v, v, v))
        }

        val analysis = analyze(FakeDecodedBitmap(width, height, pixels))

        assertEquals(TheaterPlateGradeClass.Busy, analysis.grade.gradeClass)
        assertTrue(analysis.grade.isBusy)
        assertTrue(analysis.edgeDensity > 0.35f)
        assertTrue(analysis.grade.scrimOpacity > 0.7f)
    }

    @Test
    fun saturatedDecodedBackdropGradesAsSaturated() {
        val analysis = analyze(solidBitmap(64, 36, TheaterPlateColor.rgb(230, 32, 20)))

        assertEquals(TheaterPlateGradeClass.Saturated, analysis.grade.gradeClass)
        assertTrue(analysis.grade.isSaturated)
        assertTrue(analysis.averageSaturation > 0.8f)
        assertTrue(analysis.grade.desaturation > 0.2f)
    }

    @Test
    fun lowDetailDecodedBackdropGradesAsLowDetail() {
        val analysis = analyze(solidBitmap(64, 36, TheaterPlateColor.rgb(96, 96, 96)))

        assertEquals(TheaterPlateGradeClass.LowDetail, analysis.grade.gradeClass)
        assertTrue(analysis.grade.isLowDetail)
        assertTrue(analysis.edgeDensity < 0.02f)
        assertTrue(analysis.localLuma.contrast() < 0.02f)
    }

    @Test
    fun paletteExtractsDominantAccentMutedAndStageColor() {
        val width = 32
        val height = 16
        val dominant = TheaterPlateColor.rgb(24, 48, 96)
        val accent = TheaterPlateColor.rgb(230, 80, 24)
        val pixels = IntArray(width * height) { index ->
            if (index < width * height * 3 / 4) argb(dominant) else argb(accent)
        }
        val analysis = analyze(FakeDecodedBitmap(width, height, pixels))

        assertEquals(dominant, analysis.palette.dominant)
        assertEquals(accent, analysis.palette.accent)
        assertNotEquals(TheaterPlateColor.DefaultStage, analysis.palette.stage)
        assertTrue(analysis.palette.muted.luminance() in 0f..1f)
    }

    @Test
    fun missingBackdropPrefersPosterThenThemeThenDefaultStage() {
        val analyzer = TheaterPlateAnalyzer()
        val poster = TheaterPlateColor.rgb(180, 92, 20)
        val theme = TheaterPlateColor.rgb(20, 92, 180)
        val default = TheaterPlateColor.rgb(9, 12, 15)

        val posterAnalysis = analyzer.analyzeMissingBackdrop(
            TheaterPlateSourceContext.missingBackdrop(TheaterPlateViewport.of(800, 600))
                .copy(posterColor = poster, themeColor = theme, defaultColor = default),
        )
        val themeAnalysis = analyzer.analyzeMissingBackdrop(
            TheaterPlateSourceContext.missingBackdrop(TheaterPlateViewport.of(800, 600))
                .copy(themeColor = theme, defaultColor = default),
        )
        val defaultAnalysis = analyzer.analyzeMissingBackdrop(
            TheaterPlateSourceContext.missingBackdrop(TheaterPlateViewport.of(800, 600))
                .copy(defaultColor = default),
        )

        assertEquals(TheaterPlateImageSourceKind.PosterFallback, posterAnalysis.context.source.kind)
        assertEquals(poster, posterAnalysis.palette.dominant)
        assertEquals(theme, posterAnalysis.palette.accent)
        assertEquals(TheaterPlateImageSourceKind.ThemeColorFallback, themeAnalysis.context.source.kind)
        assertEquals(theme, themeAnalysis.palette.dominant)
        assertEquals(TheaterPlateImageSourceKind.GeneratedFallback, defaultAnalysis.context.source.kind)
        assertEquals(default, defaultAnalysis.palette.dominant)
        assertEquals(TheaterPlateGradeClass.MissingBackdrop, posterAnalysis.grade.gradeClass)
        assertTrue(posterAnalysis.grade.isMissingBackdrop)
        assertEquals(0.0f, posterAnalysis.grade.plateOpacity, 0.0001f)
    }

    @Test
    fun invalidDecodedBitmapReturnsFailureWithoutThrowing() {
        val analyzer = TheaterPlateAnalyzer()
        val invalidDimensions = analyzer.analyzeDecodedBitmapNow(
            FakeDecodedBitmap(0, 36, IntArray(0)),
            backdropContext(),
        )
        val shortBuffer = analyzer.analyzeDecodedBitmapNow(
            FakeDecodedBitmap(4, 4, IntArray(3)),
            backdropContext(),
        )

        assertTrue((invalidDimensions as TheaterPlateAnalysisResult.Failure).error is TheaterPlateAnalysisError.InvalidDimensions)
        val shortError = (shortBuffer as TheaterPlateAnalysisResult.Failure).error as TheaterPlateAnalysisError.BufferTooSmall
        assertEquals(16, shortError.expected)
        assertEquals(3, shortError.actual)
    }

    @Test
    fun decodedBitmapAnalysisUsesConfiguredBackgroundDispatcher() = runTest {
        val dispatcher = Executors.newSingleThreadExecutor { runnable ->
            Thread(runnable, "theater-plate-test-worker")
        }.asCoroutineDispatcher()
        try {
            val bitmap = solidBitmap(16, 9, TheaterPlateColor.rgb(64, 72, 80))
            val result = TheaterPlateAnalyzer(bitmapDispatcher = dispatcher)
                .analyzeDecodedBitmap(bitmap, backdropContext())

            result.expectAnalysis()
            assertTrue(bitmap.readThreadName?.contains("theater-plate-test-worker") == true)
        } finally {
            dispatcher.close()
        }
    }

    @Test
    fun pendingStateCarriesFallbackForComposeWhileAnalysisRuns() {
        val theme = TheaterPlateColor.fromHex("#336699")
        val context = TheaterPlateSourceContext.missingBackdrop()
            .copy(themeColor = theme)

        val pending = TheaterPlateAnalyzer().pendingState(context)

        assertEquals(TheaterPlateGradeClass.MissingBackdrop, pending.fallback.grade.gradeClass)
        assertEquals(TheaterPlateImageSourceKind.ThemeColorFallback, pending.fallback.context.source.kind)
        assertEquals(theme, pending.fallback.palette.dominant)
    }

    @Test
    fun colorHelpersExposeLumaSaturationHexAndStageWash() {
        val color = TheaterPlateColor.fromHex("#336699") ?: error("hex should parse")

        assertEquals("#336699", color.toHex())
        assertEquals(0.363f, color.luminance(), 0.01f)
        assertEquals(0.667f, color.saturation(), 0.01f)
        assertEquals(TheaterPlateColor.rgb(14, 23, 32), color.stageWash())
        assertNull(TheaterPlateColor.fromHex("#1234"))
    }

    @Test
    fun cacheKeyReusesScopeImageTokenAndViewportClass() {
        val scope = ServerCacheScope.from("HTTP://ferrex.local/", "user-1")
        val image = ImageRequestKey("00000000-0000-0000-0000-00000000abcd", BrowseImageCategory.Backdrop)
        val sameImageDifferentCase = ImageRequestKey(image.iid.uppercase(), BrowseImageCategory.Backdrop)
        val ready = ImageResolution.Ready(image, "http://ferrex.local/api/v1/images/blob/token-a", "token-a")
        val sameReady = ImageResolution.Ready(sameImageDifferentCase, ready.url, "token-a")
        val detail = TheaterPlateViewport.of(1280, 720)
        val sameClass = TheaterPlateViewport.of(1366, 768)
        val compact = TheaterPlateViewport.of(800, 600)

        val keyA = TheaterPlateCacheKey.fromReadyResolution(scope, ready, detail)
        val keyB = TheaterPlateCacheKey.fromReadyResolution(scope, sameReady, sameClass)
        val tokenChanged = TheaterPlateCacheKey.fromReadyResolution(scope, ready.copy(token = "token-b"), detail)
        val compactKey = TheaterPlateCacheKey.fromReadyResolution(scope, ready, compact)
        val cache = TheaterPlateAnalysisCache(capacity = 4)
        var runs = 0

        val first = cache.getOrPut(keyA) {
            runs += 1
            TheaterPlateAnalyzer().analyzeMissingBackdrop(TheaterPlateSourceContext.missingBackdrop())
        }
        val second = cache.getOrPut(keyB) {
            runs += 1
            TheaterPlateAnalyzer().analyzeMissingBackdrop(TheaterPlateSourceContext.missingBackdrop())
        }

        assertEquals(keyA, keyB)
        assertNotEquals(keyA, tokenChanged)
        assertNotEquals(keyA, compactKey)
        assertEquals("w780", theaterPlateBackdropSizeForViewport(compact))
        assertEquals("w1280", theaterPlateBackdropSizeForViewport(detail))
        assertEquals(1, runs)
        assertSame(first, second)
    }

    @Test
    fun analysisCacheEvictsLeastRecentlyUsedEntry() {
        val analyzer = TheaterPlateAnalyzer()
        val scope = ServerCacheScope.from("http://ferrex.local", "user-1")
        val cache = TheaterPlateAnalysisCache(capacity = 2)
        val a = cacheKey(scope, 101)
        val b = cacheKey(scope, 102)
        val c = cacheKey(scope, 103)

        cache.put(a, analyzer.analyzeMissingBackdrop(TheaterPlateSourceContext.missingBackdrop()))
        cache.put(b, analyzer.analyzeMissingBackdrop(TheaterPlateSourceContext.missingBackdrop()))
        assertNotNull(cache[a])
        cache.put(c, analyzer.analyzeMissingBackdrop(TheaterPlateSourceContext.missingBackdrop()))

        assertNotNull(cache.peek(a))
        assertNull(cache.peek(b))
        assertNotNull(cache.peek(c))
    }

    @Test
    fun packedPixelReadsMatchTheReferenceDownsampleForEveryInputPath() {
        // 780x439 gives fractional region edges on both axes; 1280x720 is the detail-class source.
        for ((width, height) in listOf(1280 to 720, 780 to 439)) {
            val argb = alphaFixture(width, height, seed = width * 31L + height)
            val analysis = TheaterPlateAnalyzer().analyzeArgbPixels(width, height, argb, backdropContext()).expectAnalysis()
            val reference = referenceDownsample(width, height) { x, y -> argb[y * width + x] }

            // Metrics, palette and grade are unchanged pure functions of the downsample.
            assertEquals(reference, analysis.downsample)
            assertEquals(TheaterPlateColor.DefaultStage, analysis.downsample.pixels.first())
            assertEquals(analysis, TheaterPlateAnalyzer().analyze(rgba8(width, height, argb), backdropContext()).expectAnalysis())

            val opaque = IntArray(argb.size) { argb[it] or (0xff shl 24) }
            val opaqueAnalysis = TheaterPlateAnalyzer().analyzeArgbPixels(width, height, opaque, backdropContext()).expectAnalysis()
            val rgb8 = TheaterPlateAnalyzer().analyze(rgb8(width, height, opaque), backdropContext()).expectAnalysis()
            assertEquals(referenceDownsample(width, height) { x, y -> opaque[y * width + x] }, opaqueAnalysis.downsample)
            assertEquals(opaqueAnalysis, rgb8)
            assertEquals(rgb8, TheaterPlateAnalyzer().analyze(rgba8(width, height, opaque), backdropContext()).expectAnalysis())
        }
    }

    @Test
    fun reportsAllocationDeltaAgainstThePerPixelSampleReference() {
        val width = 1280
        val height = 720
        val argb = alphaFixture(width, height, seed = 7L)
        val analyzer = TheaterPlateAnalyzer()
        val context = backdropContext()
        repeat(3) { analyzer.analyzeArgbPixels(width, height, argb, context); referenceDownsample(width, height) { x, y -> argb[y * width + x] } }
        // The unit-test compile classpath is android.jar, so reach the host JVM's counter reflectively.
        val allocatedBytes = threadAllocatedBytesOrNull()
        if (allocatedBytes == null) {
            println("theater-plate allocation delta: unavailable on this JVM")
            return
        }
        val start = allocatedBytes()
        analyzer.analyzeArgbPixels(width, height, argb, context)
        val packed = allocatedBytes() - start
        val referenceStart = allocatedBytes()
        referenceDownsample(width, height) { x, y -> argb[y * width + x] }
        val reference = allocatedBytes() - referenceStart
        // Printed, not asserted: JIT escape analysis may scalar-replace the reference's samples.
        println("theater-plate allocation delta ${width}x$height: full analysis=$packed B, reference downsample=$reference B")
    }

    private fun threadAllocatedBytesOrNull(): (() -> Long)? = runCatching {
        val bean = Class.forName("java.lang.management.ManagementFactory").getMethod("getThreadMXBean").invoke(null)
        val sunBean = Class.forName("com.sun.management.ThreadMXBean")
        val read = sunBean.getMethod("getThreadAllocatedBytes", Long::class.javaPrimitiveType)
        val id = Thread.currentThread().id
        if (!sunBean.isInstance(bean) || sunBean.getMethod("isThreadAllocatedMemorySupported").invoke(bean) != true) null
        else { { read.invoke(bean, id) as Long } }
    }.getOrNull()

    /** ARGB with fully transparent, 1/255, partial and opaque alpha; the top-left region is all alpha 0. */
    private fun alphaFixture(width: Int, height: Int, seed: Long): IntArray {
        val random = java.util.Random(seed)
        return IntArray(width * height) { index ->
            val x = index % width
            val y = index / width
            val alpha = when {
                x < 64 && y < 64 -> 0
                else -> when (random.nextInt(5)) {
                    0 -> 0
                    1 -> 1
                    2 -> 255
                    else -> random.nextInt(256)
                }
            }
            (alpha shl 24) or (random.nextInt(1 shl 24))
        }
    }

    private fun rgba8(width: Int, height: Int, argb: IntArray): TheaterPlatePixelImage =
        TheaterPlatePixelImage.rgba8(width, height, ByteArray(argb.size * 4).also { bytes ->
            argb.forEachIndexed { i, p ->
                bytes[i * 4] = (p ushr 16).toByte(); bytes[i * 4 + 1] = (p ushr 8).toByte()
                bytes[i * 4 + 2] = p.toByte(); bytes[i * 4 + 3] = (p ushr 24).toByte()
            }
        })

    private fun rgb8(width: Int, height: Int, argb: IntArray): TheaterPlatePixelImage =
        TheaterPlatePixelImage.rgb8(width, height, ByteArray(argb.size * 3).also { bytes ->
            argb.forEachIndexed { i, p ->
                bytes[i * 3] = (p ushr 16).toByte(); bytes[i * 3 + 1] = (p ushr 8).toByte(); bytes[i * 3 + 2] = p.toByte()
            }
        })

    /** The pre-change downsample, one PixelSample object per source pixel, kept as the golden reference. */
    private data class ReferencePixelSample(val r: Int, val g: Int, val b: Int, val a: Int)

    private fun referenceDownsample(width: Int, height: Int, argbAt: (Int, Int) -> Int): TheaterPlateDownsample {
        val pixelAt = { x: Int, y: Int ->
            val argb = argbAt(x, y)
            ReferencePixelSample((argb ushr 16) and 0xff, (argb ushr 8) and 0xff, argb and 0xff, (argb ushr 24) and 0xff)
        }
        val maxEdge = 32
        val (targetWidth, targetHeight) = if (maxOf(width, height) <= maxEdge) width to height else if (width >= height) {
            maxEdge to ((height.toLong() * maxEdge + width.toLong() / 2L) / width.toLong()).coerceAtLeast(1L).toInt()
        } else {
            ((width.toLong() * maxEdge + height.toLong() / 2L) / height.toLong()).coerceAtLeast(1L).toInt() to maxEdge
        }
        val pixels = ArrayList<TheaterPlateColor>(targetWidth * targetHeight)
        for (ty in 0 until targetHeight) {
            val y0 = ty * height / targetHeight
            val y1 = (((ty + 1) * height / targetHeight).coerceAtLeast(y0 + 1)).coerceAtMost(height)
            for (tx in 0 until targetWidth) {
                val x0 = tx * width / targetWidth
                val x1 = (((tx + 1) * width / targetWidth).coerceAtLeast(x0 + 1)).coerceAtMost(width)
                var rSum = 0f
                var gSum = 0f
                var bSum = 0f
                var weightSum = 0f
                for (y in y0 until y1) {
                    for (x in x0 until x1) {
                        val pixel = pixelAt(x, y)
                        val weight = pixel.a / 255f
                        if (weight <= 0.000001f) continue
                        rSum += pixel.r * weight
                        gSum += pixel.g * weight
                        bSum += pixel.b * weight
                        weightSum += weight
                    }
                }
                pixels += if (weightSum <= 0.000001f) TheaterPlateColor.DefaultStage else TheaterPlateColor.rgb(
                    (rSum / weightSum).roundToInt().coerceIn(0, 255),
                    (gSum / weightSum).roundToInt().coerceIn(0, 255),
                    (bSum / weightSum).roundToInt().coerceIn(0, 255),
                )
            }
        }
        return TheaterPlateDownsample(targetWidth, targetHeight, pixels)
    }

    private fun analyze(bitmap: FakeDecodedBitmap): TheaterPlateAnalysis = TheaterPlateAnalyzer()
        .analyzeDecodedBitmapNow(bitmap, backdropContext())
        .expectAnalysis()

    private fun TheaterPlateAnalysisResult.expectAnalysis(): TheaterPlateAnalysis = when (this) {
        is TheaterPlateAnalysisResult.Success -> analysis
        is TheaterPlateAnalysisResult.Failure -> throw AssertionError(error.message)
    }

    private fun backdropContext(): TheaterPlateSourceContext = TheaterPlateSourceContext.backdrop(
        request = key(1, BrowseImageCategory.Backdrop),
        token = "backdrop-token",
        viewport = TheaterPlateViewport.of(1280, 720),
    )

    private fun cacheKey(scope: ServerCacheScope, seed: Int): TheaterPlateCacheKey {
        val ready = ImageResolution.Ready(
            key = key(seed, BrowseImageCategory.Backdrop),
            url = "http://ferrex.local/api/v1/images/blob/token-$seed",
            token = "token-$seed",
        )
        return TheaterPlateCacheKey.fromReadyResolution(scope, ready, TheaterPlateViewport.of(1280, 720))
    }

    private fun key(seed: Int, category: BrowseImageCategory): ImageRequestKey =
        ImageRequestKey(UUID(0L, seed.toLong()).toString(), category)

    private fun solidBitmap(width: Int, height: Int, color: TheaterPlateColor): FakeDecodedBitmap =
        FakeDecodedBitmap(width, height, IntArray(width * height) { argb(color) })

    private fun argb(color: TheaterPlateColor, alpha: Int = 255): Int =
        ((alpha.coerceIn(0, 255) and 0xff) shl 24) or
            ((color.r and 0xff) shl 16) or
            ((color.g and 0xff) shl 8) or
            (color.b and 0xff)

    private class FakeDecodedBitmap(
        override val width: Int,
        override val height: Int,
        private val pixels: IntArray,
    ) : TheaterPlateDecodedBitmap {
        var readThreadName: String? = null
            private set

        override fun copyArgbPixels(): IntArray {
            readThreadName = Thread.currentThread().name
            return pixels.copyOf()
        }
    }
}
