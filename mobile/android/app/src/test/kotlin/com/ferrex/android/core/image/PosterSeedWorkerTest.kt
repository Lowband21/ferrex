package com.ferrex.android.core.image

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PosterSeedWorkerTest {
    @Test
    fun oneSharedDecodedEntryIsSampledOnceWithoutStartingImageWork() = runTest {
        val counters = PosterSeedCounters()
        val worker = PosterSeedWorker(backgroundScope, counters)
        val owned = OwnedMemo()
        val read = Read(hardware = true)
        val source = Source(read)
        repeat(20) { worker.submit(owned.memo, source) }
        runCurrent()
        repeat(20) { worker.submit(owned.memo, source) }
        runCurrent()

        assertEquals(1, read.prepares)
        assertEquals(64, read.pixels)
        assertEquals(1, read.closes)
        assertEquals(0xff204060.toInt(), (owned.memo.state.value as PosterSeedMemoValue.Ready).seed.argb)
        val stats = counters.snapshot()
        assertEquals(1L, stats.samplingStarts)
        assertEquals(0L, stats.requestStarts)
        assertEquals(0L, stats.fetchStarts)
        assertEquals(0L, stats.decodeStarts)
        assertEquals(256, stats.recentSamples.single().sampleBufferPayloadBytes)
        assertEquals(256L, stats.recentSamples.single().copyAllocationBytes)
    }

    @Test
    fun oneActiveReadAndEightQueuedSourcesBoundBurstWork() = runTest {
        val counters = PosterSeedCounters()
        val worker = PosterSeedWorker(backgroundScope, counters)
        val burst = List(9) { OwnedMemo() to Source(Read()) }
        val first = OwnedMemo()
        val read = Read(onPrepare = { burst.forEach { (memo, source) -> worker.submit(memo.memo, source) } })
        worker.submit(first.memo, Source(read))
        runCurrent()

        val stats = counters.snapshot()
        assertEquals(1, stats.activeMaximum)
        assertEquals(0, stats.activeSamples)
        assertEquals(8, stats.queueMaximum)
        assertEquals(1L, stats.queueRejected)
        assertEquals(9L, stats.samplingStarts)
        assertEquals(0, burst.last().second.read.prepares)
        assertEquals(PosterSeedMemoValue.NoResult("queue-full", deferred = true), burst.last().first.memo.state.value)
        worker.submit(burst.last().first.memo, burst.last().second)
        runCurrent()
        assertTrue(burst.last().first.memo.state.value is PosterSeedMemoValue.Ready)
    }

    @Test
    fun oversizedHardwareSourceDoesNotAllocateOrReadPixels() = runTest {
        val counters = PosterSeedCounters()
        val worker = PosterSeedWorker(backgroundScope, counters)
        val owned = OwnedMemo()
        val read = Read(width = 513, height = 512, hardware = true)
        worker.submit(owned.memo, Source(read))
        runCurrent()

        assertEquals(0, read.prepares)
        assertEquals(0, read.pixels)
        assertEquals(1, read.closes)
        assertEquals(PosterSeedMemoValue.NoResult("source-size-limit"), owned.memo.state.value)
        assertEquals(0L, counters.snapshot().hardwareCopyStarts)
    }

    @Test
    fun actualReadbackAllocationIsRecordedAndRejectedBeforeSampling() = runTest {
        val counters = PosterSeedCounters()
        val worker = PosterSeedWorker(backgroundScope, counters)
        val owned = OwnedMemo()
        val read = Read(hardware = true, allocation = 1_048_577)
        worker.submit(owned.memo, Source(read))
        runCurrent()

        assertEquals(0, read.pixels)
        assertEquals(1, read.closes)
        assertEquals(PosterSeedMemoValue.NoResult("actual-copy-allocation-limit"), owned.memo.state.value)
        assertEquals(1_048_577L, counters.snapshot().recentSamples.single().copyAllocationBytes)
    }

    @Test
    fun scopeRevokedDuringNativeCopyDiscardsItsResultAndReleasesTemporary() = runTest {
        val counters = PosterSeedCounters()
        val worker = PosterSeedWorker(backgroundScope, counters)
        val owned = OwnedMemo()
        val read = Read(hardware = true, onPrepare = { owned.authorized = false })
        worker.submit(owned.memo, Source(read))
        runCurrent()

        assertEquals(0, read.pixels)
        assertEquals(1, read.closes)
        assertEquals(PosterSeedMemoValue.Idle, owned.memo.state.value)
    }

    @Test
    fun freshEpochDuringReadbackQueuesNewWorkAndDiscardsTheOldCopy() = runTest {
        val oldScope = verifiedTestScope("http://poster-seed-copy.test", "poster-owner")
        try {
            val counters = PosterSeedCounters()
            val worker = PosterSeedWorker(backgroundScope, counters)
            val memo = PosterSeedMemo(1)
            val oldPermit = PosterSeedPermit { ContentAccessAuthority.isCurrent(oldScope) }.also(memo::attach)
            val freshPermits = mutableListOf<PosterSeedPermit>()
            val next = Read(color = 0xff00ff00.toInt())
            val old = Read(hardware = true, onPrepare = {
                ContentAccessAuthority.lapse()
                val currentScope = verifiedTestScope("http://poster-seed-copy.test", "poster-owner")
                freshPermits += PosterSeedPermit { ContentAccessAuthority.isCurrent(currentScope) }.also(memo::attach)
                worker.submit(memo, Source(next))
                memo.release(oldPermit) // The old composition disposes after replacement admission.
            })
            worker.submit(memo, Source(old))
            runCurrent()

            assertEquals(0, old.pixels)
            assertEquals(1, old.closes)
            assertEquals(64, next.pixels)
            assertEquals(1, next.closes)
            assertEquals(0xff00ff00.toInt(), (memo.state.value as PosterSeedMemoValue.Ready).seed.argb)
            assertEquals(2L, counters.snapshot().samplingStarts)
            assertEquals(1, counters.snapshot().activeMaximum)
            freshPermits.forEach(memo::release)
        } finally { ContentAccessAuthority.lapse() }
    }

    @Test
    fun replacementOfTheCacheEntryOrBitmapGenerationDiscardsInFlightResult() = runTest {
        val worker = PosterSeedWorker(backgroundScope, PosterSeedCounters())
        for (entryReplaced in listOf(true, false)) {
            val owned = OwnedMemo()
            val read = Read()
            val source = Source(read)
            read.onPrepare = { if (entryReplaced) source.present = false else read.sameGeneration = false }
            worker.submit(owned.memo, source)
            runCurrent()
            assertEquals(0, read.pixels)
            assertEquals(1, read.closes)
            assertEquals(PosterSeedMemoValue.Idle, owned.memo.state.value)
        }
    }

    @Test
    fun lastOccurrenceLeavingDuringSamplingStopsAtTheNextRow() = runTest {
        val worker = PosterSeedWorker(backgroundScope, PosterSeedCounters())
        val owned = OwnedMemo()
        val read = Read(onPixel = { if (it == 1) owned.memo.release(owned.permit) })
        worker.submit(owned.memo, Source(read))
        runCurrent()

        assertEquals(8, read.pixels)
        assertEquals(1, read.closes)
        assertEquals(PosterSeedMemoValue.Idle, owned.memo.state.value)
    }

    @Test
    fun unavailableQueuedSourceIsNeverReadAndDoesNotBlockFollowingWork() = runTest {
        val worker = PosterSeedWorker(backgroundScope, PosterSeedCounters())
        val gone = OwnedMemo()
        val goneSource = Source(Read()).apply { present = false }
        val next = OwnedMemo()
        worker.submit(gone.memo, goneSource)
        worker.submit(next.memo, Source(Read()))
        runCurrent()
        assertEquals(0, goneSource.read.prepares)
        assertEquals(PosterSeedMemoValue.Idle, gone.memo.state.value)
        assertTrue(next.memo.state.value is PosterSeedMemoValue.Ready)
    }

    @Test
    fun workerClosingDuringReadbackDoesNotResurrectQueuedOrActiveMemos() = runTest {
        val counters = PosterSeedCounters()
        val jobs = Job()
        val worker = PosterSeedWorker(CoroutineScope(coroutineContext + jobs), counters)
        val active = OwnedMemo()
        val queued = OwnedMemo()
        val read = Read(hardware = true, onPrepare = {
            worker.submit(queued.memo, Source(Read()))
            worker.close()
        })
        worker.submit(active.memo, Source(read))
        runCurrent()
        assertEquals(1, read.closes)
        assertEquals(0, read.pixels)
        assertEquals(PosterSeedMemoValue.Idle, active.memo.state.value)
        assertEquals(PosterSeedMemoValue.Idle, queued.memo.state.value)
        assertEquals(0, counters.snapshot().activeSamples)
    }

    @Test
    fun failedReadIsTerminalForThatEntryAndDoesNotPoisonTheQueue() = runTest {
        val worker = PosterSeedWorker(backgroundScope, PosterSeedCounters())
        val failed = OwnedMemo()
        val broken = Read(onPrepare = { throw IllegalStateException("readback unavailable") })
        val next = OwnedMemo()
        worker.submit(failed.memo, Source(broken))
        worker.submit(next.memo, Source(Read()))
        runCurrent()
        worker.submit(failed.memo, Source(broken))
        runCurrent()
        assertEquals(1, broken.prepares)
        assertEquals(1, broken.closes)
        assertEquals(PosterSeedMemoValue.NoResult("bitmap-read-failed"), failed.memo.state.value)
        assertTrue(next.memo.state.value is PosterSeedMemoValue.Ready)
    }

    private class OwnedMemo {
        var authorized = true
        val memo = PosterSeedMemo(1)
        val permit = PosterSeedPermit { authorized }.also(memo::attach)
    }

    private class Source(val read: Read) : PosterSeedSource {
        var present = true
        override val requestId = 1L
        override fun borrow(): PosterSeedRead? = read.takeIf { present }
        override fun valid() = present
        override fun current(read: PosterSeedRead) = present && read.unchanged()
    }

    private class Read(
        override val width: Int = 8,
        override val height: Int = 8,
        override val hardware: Boolean = false,
        private val allocation: Long = 256,
        private val color: Int = 0xff204060.toInt(),
        var onPrepare: () -> Unit = {},
        private val onPixel: (Int) -> Unit = {},
    ) : PosterSeedRead {
        override val config = if (hardware) "HARDWARE" else "ARGB_8888"
        override val colorSpace = "sRGB"
        var sameGeneration = true
        var prepares = 0
        var pixels = 0
        var closes = 0
        override fun unchanged() = sameGeneration
        override fun prepare(): Long { prepares++; onPrepare(); return if (hardware) allocation else 0 }
        override fun pixel(x: Int, y: Int): Int {
            check(x in 0 until width && y in 0 until height)
            pixels++; onPixel(pixels)
            return color
        }
        override fun close() { closes++ }
    }
}
