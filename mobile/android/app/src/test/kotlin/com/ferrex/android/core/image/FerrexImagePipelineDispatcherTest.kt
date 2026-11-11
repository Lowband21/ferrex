package com.ferrex.android.core.image

import okhttp3.Call
import okhttp3.Callback
import okhttp3.Interceptor
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class FerrexImagePipelineDispatcherTest {
    @Test fun imageClientSharesTheApiClientDispatcherAndPlumbing() {
        val auth = Interceptor { chain -> chain.proceed(chain.request()) }
        val api = OkHttpClient.Builder().addInterceptor(auth).build()

        val gauge = ImageBlobCallGauge()
        val image = FerrexImagePipeline.imageHttpClient(api, gauge)

        assertSame(api.dispatcher, image.dispatcher)
        assertSame(api.connectionPool, image.connectionPool)
        // The blob gauge is the outermost interceptor, then the tag that keeps a failed image from
        // counting as an outage (D6); the API chain follows unchanged.
        assertSame(gauge, image.interceptors.first())
        assertEquals(api.interceptors, image.interceptors.drop(2))
        assertEquals(1, api.interceptors.size)
        assertSame(api.authenticator, image.authenticator)
    }

    @Test fun imageClientNeverPermitsMoreConcurrentRequestsThanTheApiClient() {
        // Regression guard: a wider blob dispatcher let blob streams crowd out
        // collection card-summary calls. Non-default API limits also catch a fresh
        // default Dispatcher (5 per host, 64 total) being reintroduced.
        listOf(1 to 1, 2 to 3, 5 to 64).forEach { (perHost, total) ->
            val api = OkHttpClient.Builder().dispatcher(okhttp3.Dispatcher().apply {
                maxRequests = total
                maxRequestsPerHost = perHost
            }).build()
            val image = FerrexImagePipeline.imageHttpClient(api)
            assertTrue(
                "image client allows ${image.dispatcher.maxRequestsPerHost} per host, API client $perHost",
                image.dispatcher.maxRequestsPerHost <= api.dispatcher.maxRequestsPerHost,
            )
            assertTrue(
                "image client allows ${image.dispatcher.maxRequests} in total, API client $total",
                image.dispatcher.maxRequests <= api.dispatcher.maxRequests,
            )
        }
    }

    @Test fun blobCallsFillTheSharedPerHostBudgetAndApiCallsQueueBehindThem() {
        MockWebServer().use { server ->
            val api = OkHttpClient()
            val limit = api.dispatcher.maxRequestsPerHost
            val total = limit + 5
            val arrived = CountDownLatch(limit)
            val release = CountDownLatch(1)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    arrived.countDown()
                    release.await(8, TimeUnit.SECONDS)
                    return MockResponse().setBody("blob")
                }
            }
            server.start()
            val gauge = ImageBlobCallGauge()
            val client = FerrexImagePipeline.imageHttpClient(api, gauge)
            val done = CountDownLatch(total + 1)
            val callback = object : Callback {
                override fun onFailure(call: Call, e: IOException) = done.countDown()
                override fun onResponse(call: Call, response: Response) { response.close(); done.countDown() }
            }
            try {
                repeat(total) { index ->
                    client.newCall(Request.Builder().url(server.url("/api/v1/images/blob/g$index")).build())
                        .enqueue(callback)
                }
                assertTrue(arrived.await(5, TimeUnit.SECONDS))
                // An API call to the same host (e.g. card summaries) waits in the same queue.
                api.newCall(Request.Builder().url(server.url("/api/v1/collections/summary")).build())
                    .enqueue(callback)
                // Give the dispatcher a chance to (wrongly) promote calls beyond the limit.
                Thread.sleep(200)
                assertEquals(limit, api.dispatcher.runningCallsCount())
                assertEquals(total - limit + 1, api.dispatcher.queuedCallsCount())
                // Only blob calls are counted by the gauge.
                assertEquals(limit, gauge.current)
                assertEquals(limit, gauge.maximum)
            } finally {
                release.countDown()
            }
            assertTrue(done.await(10, TimeUnit.SECONDS))
            assertEquals(limit, gauge.maximum)
            assertEquals(0, gauge.current)
        }
    }

    @Test fun fetchTrackerCountsEachFetchOnceAndReleasesWithoutFetchEnd() {
        val counters = PosterSeedCounters()
        val first = PosterSeedFetchTracker(counters)
        val second = PosterSeedFetchTracker(counters)
        val third = PosterSeedFetchTracker(counters)

        first.start()
        second.start()
        third.start()
        assertEquals(3, counters.snapshot().activeCoilFetches)
        assertEquals(3, counters.snapshot().maxConcurrentCoilFetches)

        // fetchEnd then onSuccess: released once.
        first.release()
        first.release()
        assertEquals(2, counters.snapshot().activeCoilFetches)
        // Fetcher threw (no fetchEnd): onError releases.
        second.release()
        assertEquals(1, counters.snapshot().activeCoilFetches)
        // A second fetchStart on the same request closes the still-open first one.
        third.start()
        assertEquals(1, counters.snapshot().activeCoilFetches)
        // onCancel releases; a later release is a no-op and never goes negative.
        third.release()
        third.release()
        val drained = counters.snapshot()
        assertEquals(0, drained.activeCoilFetches)
        assertEquals(3, drained.maxConcurrentCoilFetches)
        assertEquals(4, drained.fetchStarts)
    }

    @Test fun successCountsAreSplitByDataSource() {
        val counters = PosterSeedCounters()
        counters.success(PosterSeedLoadSource.MemoryCache)
        repeat(2) { counters.success(PosterSeedLoadSource.Disk) }
        repeat(3) { counters.success(PosterSeedLoadSource.Network) }
        counters.success(PosterSeedLoadSource.Other)

        val snapshot = counters.snapshot()
        assertEquals(7, snapshot.loadSuccesses)
        assertEquals(1, snapshot.memoryHits)
        assertEquals(2, snapshot.diskSuccesses)
        assertEquals(3, snapshot.networkSuccesses)
        assertEquals(0, snapshot.blobCallsInFlight)
    }
}
