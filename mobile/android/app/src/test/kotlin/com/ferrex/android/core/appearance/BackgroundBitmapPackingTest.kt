package com.ferrex.android.core.appearance

import com.ferrex.android.core.appearance.background.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicReference

class BackgroundBitmapPackingTest {
    @Test fun semanticArgbIgnoresByteOrderAndRejectsInvalidRows() {
        for (order in listOf(ByteOrder.BIG_ENDIAN, ByteOrder.LITTLE_ENDIAN)) {
            val input = ByteBuffer.wrap(byteArrayOf(0x12, 0x34, 0x56, -1, -128, 0, -1, -1)).order(order)
            val row = IntArray(2)
            BackgroundBitmapAdapter.packRow(input, row)
            assertArrayEquals(intArrayOf(0xff123456.toInt(), 0xff8000ff.toInt()), row)
        }
        assertThrows(IllegalArgumentException::class.java) { BackgroundBitmapAdapter.packRow(ByteBuffer.wrap(byteArrayOf(1, 2, 3, 0)), IntArray(1)) }
        assertThrows(IllegalArgumentException::class.java) { BackgroundBitmapAdapter.packRow(ByteBuffer.allocate(3), IntArray(1)) }
    }

    @Test fun packsFullRowsAndOnlyDiscardsUnpublishedSurfaces() {
        val surfaces = ArrayList<TestPixelSurface>()
        val adapter = BackgroundBitmapAdapter({ TestPixelSurface().also(surfaces::add) })
        val pixels = opaquePixels(0x12)
        pixels[1] = 0x34; pixels[2] = 0x56
        val first = adapter.make(ByteBuffer.wrap(pixels), "first") { true }!!
        adapter.adopt(BackgroundTarget.Selected, first)
        assertEquals(BACKGROUND_HEIGHT, surfaces[0].rows)
        assertEquals(0xff123456.toInt(), surfaces[0].first)
        var checks = 0
        assertNull(adapter.make(ByteBuffer.wrap(pixels), "cancelled") { ++checks < 10 })
        assertTrue(surfaces[1].discarded)
        adapter.drop(BackgroundTarget.Selected)
        assertFalse(surfaces[0].discarded)
        assertEquals(BACKGROUND_HEIGHT, surfaces[0].rows)
        assertEquals(BACKGROUND_RGBA_BYTES.toLong(), adapter.trackedBytes)
    }

    @Test fun retainedOldHandleRejectsNextAllocationBeforeCallingFactory() {
        val surfaces = ArrayList<TestPixelSurface>()
        val adapter = BackgroundBitmapAdapter({ TestPixelSurface().also(surfaces::add) }, 2L * BACKGROUND_RGBA_BYTES)
        val input = ByteBuffer.wrap(opaquePixels(31))
        val old = adapter.make(input, "old") { true }!!
        adapter.adopt(BackgroundTarget.Selected, old)
        val current = adapter.make(input, "current") { true }!!
        adapter.adopt(BackgroundTarget.Selected, current)
        assertThrows(IllegalStateException::class.java) { adapter.make(input, "third") { true } }
        assertEquals(2, surfaces.size)
        assertEquals(2L * BACKGROUND_RGBA_BYTES, adapter.trackedBytes)
        assertSame(surfaces[0].image, old.image)
        assertTrue(surfaces.none { it.discarded })
        val failure = AtomicReference<Throwable>()
        Thread { try { adapter.drop(BackgroundTarget.Selected) } catch (error: Throwable) { failure.set(error) } }.apply { start(); join() }
        assertTrue(failure.get() is IllegalStateException)
    }
}

internal fun opaquePixels(red: Int): ByteArray = ByteArray(BACKGROUND_RGBA_BYTES).also { bytes ->
    for (i in bytes.indices step 4) { bytes[i] = red.toByte(); bytes[i + 3] = -1 }
}
