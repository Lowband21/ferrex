package com.ferrex.android.core.image

import org.junit.Assert.*
import org.junit.Test

class PosterSeedReducerTest {
    @Test
    fun transparentPixelsCannotTintTheVisiblePoster() {
        val pixels = IntArray(64) { 0x0000ff00 }
        pixels[0] = 0xffff0000.toInt()
        pixels[1] = 0x800000ff.toInt()
        assertEquals(0xffaa0055.toInt(), PosterSeedReducer.reduce(pixels)?.argb)
        assertNull(PosterSeedReducer.reduce(IntArray(64) { 0x00123456 }))
    }

    @Test
    fun tinyAndLargePosterCoordinatesStayInsideTheDecodedBitmap() {
        for (length in listOf(1, 2, 7, 8, 341, 512)) {
            val samples = (0 until 8).map { PosterSeedReducer.coordinate(it, length) }
            assertTrue(samples.all { it in 0 until length })
            assertEquals(samples.sorted(), samples)
        }
        assertEquals(List(8) { 0 }, (0 until 8).map { PosterSeedReducer.coordinate(it, 1) })
    }
}
