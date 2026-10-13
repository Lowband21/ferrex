package com.ferrex.android.core.image

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ReflectedArtTest {
    @Test fun aspectPayloadAndMonochromeStayBoundedWithoutInventingColor() {
        val image = ReflectedArtReducer.prepare(Read(128, 512) { _, _ -> 0xff444444.toInt() }) { true }!!
        assertEquals(32, image.width); assertEquals(128, image.height)
        assertEquals(0xff444444.toInt(), image.seed.argb)
        assertTrue(image.pixels.all { it == 0xff444444.toInt() })
        assertTrue(image.pixels.size * 4 <= DerivedArtCache.MAX_ENTRY_BYTES)
    }
    @Test fun transparentEdgesArePremultipliedAndEmptyArtStaysNeutral() {
        assertNull(ReflectedArtReducer.prepare(Read() { _, _ -> 0 }) { true })
        val image = ReflectedArtReducer.prepare(Read(32, 16) { x, _ -> if (x < 16) 0xffff0000.toInt() else 0 }) { true }!!
        val edge = image.pixels[8 * image.width + 16]
        assertTrue(edge ushr 24 in 1..254)
        assertEquals(255, (edge ushr 16) and 255)
        assertEquals(0, edge and 65535)
    }
    @Test fun revocationDuringReadbackCannotPublishAndClosesTheRead() = runTest {
        var allowed = true
        val cache = DerivedArtCache(backgroundScope) { _: PosterSeedRead, _: () -> Boolean -> DerivedArtwork(7, 4) }
        val entry = cache.entry(Any())!!
        val permit = PosterSeedPermit { allowed }.also(entry::attach)
        val read = Read(onPrepare = { allowed = false })
        cache.submit(entry, Source(read)); runCurrent()
        assertEquals(DerivedArtValue.Idle, entry.state.value)
        assertEquals(1, read.closes)
        entry.release(permit); cache.close()
    }
    @Test fun oldClaimCannotPublishIntoReattachedOccurrence() {
        val entry = DerivedArtEntry<Int>()
        val old = PosterSeedPermit { true }.also(entry::attach)
        val claim = entry.claim()!!; entry.release(old)
        val current = PosterSeedPermit { true }.also(entry::attach)
        val newClaim = entry.claim()!!
        entry.complete(claim, DerivedArtValue.Ready(DerivedArtwork(1, 4)))
        assertEquals(DerivedArtValue.Pending(newClaim), entry.state.value)
        entry.complete(newClaim, DerivedArtValue.Ready(DerivedArtwork(2, 4)))
        assertEquals(2, (entry.state.value as DerivedArtValue.Ready).artwork.value)
        entry.release(current)
    }
    @Test fun decodeReplacementAndCacheEvictionRetireOldPublishedPixels() = runTest {
        val cache = DerivedArtCache(backgroundScope) { _: PosterSeedRead, _: () -> Boolean -> DerivedArtwork(9, 4) }
        val oldIdentity = Any()
        val old = cache.entry(oldIdentity)!!
        val permit = PosterSeedPermit { true }.also(old::attach)
        cache.submit(old, Source(Read())); runCurrent()
        assertTrue(old.state.value is DerivedArtValue.Ready)
        val replacement = cache.entry(Any())!!
        assertEquals(DerivedArtValue.Idle, replacement.state.value)
        repeat(DerivedArtCache.MAX_ENTRIES) { cache.entry(Any()) }
        assertEquals(DerivedArtValue.Idle, old.state.value)
        assertNull(old.claim())
        old.release(permit); cache.close()
    }
    @Test fun oneActivePreparationEightQueuedSourcesAndSharedReuseBoundBurstWork() = runTest {
        var preparations = 0
        lateinit var cache: DerivedArtCache<Int>
        val permits = mutableListOf<PosterSeedPermit>()
        val queued = mutableListOf<DerivedArtEntry<Int>>()
        cache = DerivedArtCache(backgroundScope) { _, _ ->
            preparations++
            if (preparations == 1) repeat(9) {
                val next = cache.entry(Any())!!
                permits += PosterSeedPermit { true }.also(next::attach)
                queued += next; cache.submit(next, Source(Read()))
            }
            DerivedArtwork(1, 4)
        }
        val first = cache.entry(Any())!!
        permits += PosterSeedPermit { true }.also(first::attach)
        repeat(10) { cache.submit(first, Source(Read())) }; runCurrent()
        assertEquals(9, preparations)
        assertEquals(DerivedArtValue.NoResult("queue-full", deferred = true), queued.last().state.value)
        repeat(10) { cache.submit(first, Source(Read())) }; runCurrent()
        assertEquals(9, preparations)
        permits += PosterSeedPermit { true }.also(queued.last()::attach)
        cache.submit(queued.last(), Source(Read())); runCurrent()
        assertEquals(10, preparations)
        cache.close(); assertEquals(DerivedArtValue.Idle, first.state.value)
        permits.forEach { it.close() }
    }
    private class Source(val read: Read) : PosterSeedSource {
        override val requestId = 1L
        override fun borrow() = read
        override fun valid() = true
        override fun current(read: PosterSeedRead) = true
    }
    private class Read(override val width: Int = 16, override val height: Int = 16,
        val onPrepare: () -> Unit = {}, val color: (Int, Int) -> Int = { _, _ -> 0xff123456.toInt() }) : PosterSeedRead {
        override val hardware = false
        override val config = "ARGB_8888"
        override val colorSpace = "sRGB"
        var closes = 0
        override fun unchanged() = true
        override fun prepare(): Long { onPrepare(); return 0 }
        override fun pixel(x: Int, y: Int) = color(x, y)
        override fun close() { closes++ }
    }
}
