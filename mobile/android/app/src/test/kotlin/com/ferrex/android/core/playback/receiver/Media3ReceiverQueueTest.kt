@file:androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
package com.ferrex.android.core.playback.receiver

import android.app.Application
import androidx.media3.exoplayer.ExoPlayer
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class Media3ReceiverQueueTest {
    @Test fun queueJoinWaitsForEarlierActualPlaybackThreadWork() {
        val player = ExoPlayer.Builder(RuntimeEnvironment.getApplication()).build()
        val entered = CountDownLatch(1); val released = CountDownLatch(1)
        val owner = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            player.createMessage { _, _ -> entered.countDown(); released.await() }.setLooper(player.playbackLooper).send()
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            val barrier = Media3NativeQueue.after(player)
            val joined = CompletableDeferred<Unit>()
            val work = owner.launch { barrier.join(); joined.complete(Unit) }
            assertFalse(joined.isCompleted)
            released.countDown()
            runBlocking { withTimeout(5000) { work.join(); joined.await() } }
            assertTrue(joined.isCompleted)
        } finally { released.countDown(); owner.cancel(); player.release() }
    }

    @Test fun actualSampleWatermarkSurvivesGapsAndOnlyNativeGenerationResetsIt() {
        val positions = ReceiverActualPosition()
        assertNull(positions.retained(2))
        val actual = positions.sampled(2, 12000, 100000)
        assertEquals(actual, positions.retained(2)) // Seeking/loading or control-epoch change has no new actual event.
        val confirmed = positions.sampled(2, 24000, 100000)
        assertTrue(confirmed.eventSequence > actual.eventSequence)
        assertNull(positions.retained(3))
        val replacement = positions.sampled(3, 0, null)
        assertTrue(replacement.eventSequence > confirmed.eventSequence)
    }
}
