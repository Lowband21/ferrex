package com.ferrex.android.core.image

import com.ferrex.android.core.library.LibrarySyncFailure
import com.ferrex.android.core.library.LibrarySyncResult
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.toFlatBufferUuid
import com.ferrex.android.core.library.toJavaUuidOrNull
import com.ferrex.android.core.library.toUuidString
import com.google.flatbuffers.FlatBufferBuilder
import ferrex.image.ImageManifestEntry
import ferrex.image.ImageManifestRequest
import ferrex.image.ImageManifestResponse
import ferrex.image.ImageStatus
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class, ExperimentalCoroutinesApi::class)
class ImageRepositoryTest {
    @get:Rule
    val temporaryFolder = TemporaryFolder()

    @Test
    fun flatBuffersRoundTripPreservesCategoryStatusAndRetryTiming() {
        val poster = key(1, BrowseImageCategory.Poster)
        val backdrop = key(1, BrowseImageCategory.Backdrop)
        val profile = key(2, BrowseImageCategory.Profile)

        val request = ImageManifestRequest.getRootAsImageManifestRequest(
            ImageFlatBuffers.buildManifestRequest(listOf(backdrop, poster, profile)).asFlatBuffer(),
        )

        assertEquals(3, request.queriesLength)
        assertEquals(backdrop.category.flatBufferValue, request.queries(0)?.category)
        assertEquals(backdrop.iid, request.queries(0)?.iid?.toUuidString())
        assertEquals(poster.category.flatBufferValue, request.queries(1)?.category)
        assertEquals(profile.category.flatBufferValue, request.queries(2)?.category)

        val records = ImageFlatBuffers.parseManifestResponse(
            manifestResponse(
                ImageManifestRecord(poster, ManifestImageStatus.Ready("poster-token")),
                ImageManifestRecord(backdrop, ManifestImageStatus.Pending(2_500)),
                ImageManifestRecord(profile, ManifestImageStatus.Failed("profile missing")),
            ),
        )

        assertEquals(3, records.size)
        assertEquals(ManifestImageStatus.Ready("poster-token"), records[0].status)
        assertEquals(ManifestImageStatus.Pending(2_500), records[1].status)
        assertEquals(ManifestImageStatus.Failed("profile missing"), records[2].status)
        assertEquals(BrowseImageCategory.Backdrop, records[1].key.category)
    }

    @Test
    fun resolveMapsEveryCategoryToImmutableBlobUrlsAndPosterOnlyIidFallback() = runTest {
        val fixture = Fixture()
        val keys = BrowseImageCategory.entries.mapIndexed { index, category -> key(10 + index, category) }
        fixture.transport.result = LibrarySyncResult.Success(
            keys.mapIndexed { index, requestKey ->
                ImageManifestRecord(requestKey, ManifestImageStatus.Ready("token-$index"))
            },
        )

        val resolved = fixture.repository.resolveImages(fixture.scope, keys)

        assertEquals(keys, fixture.transport.requested.single())
        keys.forEachIndexed { index, requestKey ->
            val ready = resolved[requestKey] as ImageResolution.Ready
            assertEquals("http://ferrex.local/api/v1/images/blob/token-$index", ready.url)
            assertFalse(ready.stale)
        }
        assertNotNull(PosterOnlyIidFallback.url(fixture.scope.canonicalServerUrl, keys.first { it.category == BrowseImageCategory.Poster }))
        assertNull(PosterOnlyIidFallback.url(fixture.scope.canonicalServerUrl, keys.first { it.category == BrowseImageCategory.Backdrop }))
        assertNull(PosterOnlyIidFallback.url(fixture.scope.canonicalServerUrl, keys.first { it.category == BrowseImageCategory.Profile }))
        assertNull(PosterOnlyIidFallback.url(fixture.scope.canonicalServerUrl, keys.first { it.category == BrowseImageCategory.Episode }))
    }

    @Test
    fun pendingEntriesExposeExactRetryTimingWithoutBlockingInterceptor() = runTest {
        val fixture = Fixture(clockMillis = { 10_000L })
        val image = key(20, BrowseImageCategory.Poster)
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(ImageManifestRecord(image, ManifestImageStatus.Pending(2_750))),
        )

        val pending = fixture.repository.resolveImages(fixture.scope, listOf(image))[image] as ImageResolution.Pending

        assertEquals(2_750, pending.retryAfterMillis)
        assertEquals(12_750, pending.retryAtMillis)
        assertEquals("pending", pending.label)
    }

    @Test
    fun failedMissingAndInvalidImagesProduceDeterministicStates() = runTest {
        val fixture = Fixture()
        val failed = key(30, BrowseImageCategory.Profile)
        val invalid = ImageRequestKey("not-a-uuid", BrowseImageCategory.Poster)
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(ImageManifestRecord(failed, ManifestImageStatus.Failed("profile missing"))),
        )

        val resolved = fixture.repository.resolveImages(fixture.scope, listOf(failed, invalid))

        val failedState = resolved[failed] as ImageResolution.Failed
        assertEquals("profile missing", failedState.reason)
        assertEquals("failed", failedState.label)
        val placeholder = resolved[invalid] as ImageResolution.Placeholder
        assertEquals("placeholder", placeholder.label)
        assertTrue(placeholder.reason.contains("valid UUID"))
    }

    @Test
    fun offlineFailureUsesStaleManifestWithoutBlockingGridState() = runTest {
        val fixture = Fixture()
        val image = key(40, BrowseImageCategory.Backdrop)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(image, ManifestImageStatus.Ready("cached-token")))
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline"))

        val ready = fixture.repository.resolveImages(fixture.scope, listOf(image))[image] as ImageResolution.Ready

        assertTrue(ready.stale)
        assertEquals("stale-offline-ready", ready.label)
        assertEquals("offline", ready.offlineMessage)
        assertEquals("http://ferrex.local/api/v1/images/blob/cached-token", ready.url)
    }

    @Test
    fun cachedPostersRecoverFromAGatewayFailureInPlaceWithTheSameUrls() = runTest {
        val fixture = Fixture()
        val posters = listOf(key(42, BrowseImageCategory.Poster), key(43, BrowseImageCategory.Poster))
        val records = posters.map { ImageManifestRecord(it, ManifestImageStatus.Ready("cached-${it.iid}")) }
        records.forEach { fixture.cache.writeManifestEntry(fixture.scope, it) }
        val controller = controller(fixture)
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Http(502, "Bad Gateway", 8_000))
        controller.setVisibleImages(fixture.scope, posters)
        runCurrent()
        val cached = posters.map { controller.state.value.resolutionFor(it) as ImageResolution.Ready }
        assertTrue(cached.all { it.stale && it.offlineMessage == "Bad Gateway" })
        assertTrue(fixture.cache.diagnosticSnapshot(fixture.scope).staleOfflineMarkerPresent)

        fixture.transport.result = LibrarySyncResult.Success(records)
        advanceTimeBy(7_999)
        assertEquals(1, fixture.transport.requested.size)
        advanceTimeBy(1)
        runCurrent()
        // A retry that just rereads Ready records from disk would falsely look like recovery.
        assertEquals(listOf(posters, posters), fixture.transport.requested)
        cached.forEach { old ->
            val recovered = controller.state.value.resolutionFor(old.key) as ImageResolution.Ready
            assertEquals(old.url, recovered.url)
            assertFalse(recovered.stale)
            assertNull(recovered.offlineMessage)
        }
        assertFalse(fixture.cache.diagnosticSnapshot(fixture.scope).staleOfflineMarkerPresent)
        assertNull(controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test
    fun aNonRetryableManifestResponseDoesNotPollOrResurrectDeniedPosters() = runTest {
        val fixture = Fixture()
        val poster = key(44, BrowseImageCategory.Poster)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(poster, ManifestImageStatus.Ready("cached")))
        val controller = controller(fixture)
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Http(400, "Bad Request"))
        controller.setVisibleImages(fixture.scope, listOf(poster))
        runCurrent()
        assertTrue((controller.state.value.resolutionFor(poster) as ImageResolution.Ready).stale)
        assertNull(controller.state.value.scheduledRetryAtMillis)

        controller.setVisibleImages(fixture.scope, emptyList())
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Http(403, "Forbidden"))
        controller.setVisibleImages(fixture.scope, listOf(poster))
        runCurrent()
        controller.retryVisibleNow()
        advanceTimeBy(30_000)
        assertEquals(2, fixture.transport.requested.size)
        assertFalse((controller.state.value.resolutionFor(poster) as ImageResolution.Failed).retryable)
        assertEquals(ManifestCacheRead.Missing, fixture.cache.readManifestEntry(fixture.scope, poster))
        controller.close()
    }

    @Test
    fun aBrokenCachedBlobCannotBypassManifestRetryAfterOnResumeOrRestoration() = runTest {
        val fixture = Fixture()
        val image = key(41, BrowseImageCategory.Poster)
        val controller = controller(fixture)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(image, ManifestImageStatus.Ready("old")))
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Http(429, "busy", 12_000))
        controller.setVisibleImages(fixture.scope, listOf(image))
        runCurrent()
        val stale = controller.state.value.resolutionFor(image) as ImageResolution.Ready
        assertTrue(stale.stale)

        // The cached token is still usable until the image request reports it missing.
        controller.checkToken(stale)
        advanceTimeBy(6_000)
        controller.retryVisibleNow(restored = false)
        advanceTimeBy(5_999)
        assertEquals(1, fixture.transport.requested.size)
        assertEquals(12_000L, controller.state.value.scheduledRetryAtMillis)

        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Http(503, "busy", 20_000))
        advanceTimeBy(1)
        runCurrent()
        assertEquals(32_000L, controller.state.value.scheduledRetryAtMillis)
        controller.retryVisibleNow()
        advanceTimeBy(19_999)
        assertEquals(2, fixture.transport.requested.size)

        fixture.transport.result = LibrarySyncResult.Success(
            listOf(ImageManifestRecord(image, ManifestImageStatus.Ready("new"))),
        )
        advanceTimeBy(1)
        runCurrent()
        assertEquals("new", (controller.state.value.resolutionFor(image) as ImageResolution.Ready).token)
        assertEquals(3, fixture.transport.requested.size)
        assertNull(controller.state.value.scheduledRetryAtMillis)
        controller.close()
    }

    @Test
    fun retryRefreshesOnlyVisiblePendingAndFailedImagesAndKeepsReadyResolutions() = runTest {
        val fixture = Fixture()
        val ready = key(50, BrowseImageCategory.Poster)
        val pending = key(51, BrowseImageCategory.Poster)
        val failed = key(52, BrowseImageCategory.Episode)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(ready, ManifestImageStatus.Ready("ready-token")))
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(pending, ManifestImageStatus.Pending(1_000)))
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(failed, ManifestImageStatus.Failed("missing")))
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(
                ImageManifestRecord(pending, ManifestImageStatus.Ready("pending-token")),
                ImageManifestRecord(failed, ManifestImageStatus.Pending(3_000)),
            ),
        )

        val resolved = fixture.repository.retryPendingOrFailed(fixture.scope, listOf(ready, pending, failed))

        assertEquals(listOf(pending, failed), fixture.transport.requested.single())
        assertEquals("ready-token", (resolved[ready] as ImageResolution.Ready).token)
        assertEquals("pending-token", (resolved[pending] as ImageResolution.Ready).token)
        assertEquals(3_000, (resolved[failed] as ImageResolution.Pending).retryAfterMillis)
    }

    @Test
    fun retryFetchesMissingVisibleImagesAfterManifestTransportFailure() = runTest {
        val fixture = Fixture()
        val image = key(53, BrowseImageCategory.Backdrop)
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline"))

        val failed = fixture.repository.resolveImages(fixture.scope, listOf(image))[image] as ImageResolution.Failed

        assertTrue(failed.retryable)
        assertTrue(fixture.cache.readManifestEntry(fixture.scope, image) is ManifestCacheRead.Missing)
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(ImageManifestRecord(image, ManifestImageStatus.Ready("recovered-token"))),
        )

        val retried = fixture.repository.retryPendingOrFailed(fixture.scope, listOf(image))

        assertEquals(listOf(listOf(image), listOf(image)), fixture.transport.requested)
        assertEquals("recovered-token", (retried[image] as ImageResolution.Ready).token)
    }

    @Test
    fun retryQuarantinesCorruptMetadataAndRefreshesReadyManifest() = runTest {
        val fixture = Fixture()
        val image = key(54, BrowseImageCategory.Poster)
        val manifestFile = fixture.cache.debugManifestFile(fixture.scope, image)
        manifestFile.parentFile?.mkdirs()
        manifestFile.writeText("iid=${image.iid}\ncategory=poster\nstatus=ready\n")
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(ImageManifestRecord(image, ManifestImageStatus.Ready("recovered-token"))),
        )

        val retried = fixture.repository.retryPendingOrFailed(fixture.scope, listOf(image))

        assertEquals(listOf(listOf(image)), fixture.transport.requested)
        assertEquals("recovered-token", (retried[image] as ImageResolution.Ready).token)
        assertTrue(fixture.cache.quarantinedManifestFiles(fixture.scope).isNotEmpty())
        val healed = fixture.cache.readManifestEntry(fixture.scope, image) as ManifestCacheRead.Valid
        assertEquals(ManifestImageStatus.Ready("recovered-token"), healed.record.status)
    }

    @Test
    fun diagnosticsCountImageManifestStatusesStaleQuarantineAndRetryBatch() = runTest {
        val fixture = Fixture()
        val ready = key(55, BrowseImageCategory.Poster)
        val pending = key(56, BrowseImageCategory.Backdrop)
        val failed = key(57, BrowseImageCategory.Episode)
        val quarantined = key(58, BrowseImageCategory.Profile)
        val corrupt = key(59, BrowseImageCategory.Poster)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(ready, ManifestImageStatus.Ready("ready-token")))
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(pending, ManifestImageStatus.Pending(1_000)))
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(failed, ManifestImageStatus.Failed("not available")))
        fixture.cache.debugManifestFile(fixture.scope, quarantined).apply {
            parentFile?.mkdirs()
            writeText("iid=${quarantined.iid}\ncategory=profile\nstatus=ready\n")
        }
        assertTrue(fixture.cache.readManifestEntry(fixture.scope, quarantined) is ManifestCacheRead.Corrupt)
        fixture.cache.debugManifestFile(fixture.scope, corrupt).apply {
            parentFile?.mkdirs()
            writeText("iid=${corrupt.iid}\ncategory=poster\nstatus=ready\n")
        }
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline"))

        fixture.repository.resolveImages(fixture.scope, listOf(ready))
        val stale = fixture.cache.diagnosticSnapshot(fixture.scope)

        assertTrue(stale.staleOfflineMarkerPresent)
        assertEquals(1, stale.manifestStatus.readyCount)
        assertEquals(1, stale.manifestStatus.pendingCount)
        assertEquals(1, stale.manifestStatus.failedCount)
        assertEquals(3, stale.manifestStatus.staleCount)
        assertEquals(1, stale.manifestStatus.corruptCount)
        assertEquals(1, stale.quarantineFileCount)
        assertEquals(1, stale.quarantineReasonFileCount)
        assertEquals("failure", stale.lastManifestBatch?.lastOutcome)
        assertEquals("Network", stale.lastManifestBatch?.lastFailureKind)

        fixture.transport.result = LibrarySyncResult.Success(
            listOf(ImageManifestRecord(pending, ManifestImageStatus.Ready("pending-healed"))),
        )
        fixture.repository.retryPendingOrFailed(fixture.scope, listOf(ready, pending))
        val healed = fixture.cache.diagnosticSnapshot(fixture.scope)

        assertFalse(healed.staleOfflineMarkerPresent)
        assertEquals(2, healed.manifestStatus.readyCount)
        assertEquals(0, healed.manifestStatus.pendingCount)
        assertEquals("success", healed.lastManifestBatch?.lastOutcome)
        assertEquals("retry", healed.lastManifestBatch?.lastKind)
        assertNotNull(healed.lastManifestBatch?.lastRetryEpochMs)
        assertEquals(1, healed.lastManifestBatch?.lastRequestedKeyCount)
        assertEquals(1, healed.lastManifestBatch?.lastReadyCount)
    }

    @Test
    fun selectedAndAllImageCacheClearRemoveMetadataAndCoilBlobs() {
        val fixture = Fixture()
        val first = key(60, BrowseImageCategory.Poster)
        val second = key(61, BrowseImageCategory.Backdrop)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(first, ManifestImageStatus.Ready("first")))
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(second, ManifestImageStatus.Ready("second")))
        val coilBlob = fixture.cache.coilDiskCacheDir(fixture.scope).resolve("opaque-coil-entry")
        coilBlob.parentFile?.mkdirs()
        coilBlob.writeText("blob")

        val selected = fixture.repository.clearSelectedImages(fixture.scope, listOf(first))

        assertTrue(selected.complete)
        assertTrue(selected.checkedTargets > 0)
        assertTrue(fixture.cache.readManifestEntry(fixture.scope, first) is ManifestCacheRead.Missing)
        assertTrue(fixture.cache.readManifestEntry(fixture.scope, second) is ManifestCacheRead.Valid)
        assertFalse(coilBlob.exists())

        val all = fixture.repository.clearAllImages(fixture.scope)

        assertTrue(all.complete)
        assertTrue(fixture.cache.readManifestEntry(fixture.scope, second) is ManifestCacheRead.Missing)
    }

    @Test
    fun failedImageDeletesCannotCompleteWhileRequestedBlobsRemain() {
        val fixture = Fixture()
        val first = key(62, BrowseImageCategory.Poster)
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(first, ManifestImageStatus.Ready("first")))
        val blobs = fixture.cache.coilDiskCacheDir(fixture.scope)
        val blob = blobs.resolve("read-only-parent-entry").apply { writeText("fixture blob") }
        assertTrue(blobs.setWritable(false))
        try {
            assertFalse(blobs.canWrite())
            val selected = fixture.repository.clearSelectedImages(fixture.scope, listOf(first))
            assertFalse(selected.complete)
            assertTrue(selected.failedDeletes > 0)
            assertTrue(blob.exists())
            assertTrue(fixture.cache.readManifestEntry(fixture.scope, first) is ManifestCacheRead.Missing)
            val all = fixture.repository.clearAllImages(fixture.scope)
            assertFalse(all.complete)
            assertTrue(all.remainingTargets > 0)
            assertTrue(blob.exists())
        } finally {
            assertTrue(blobs.setWritable(true))
        }
        assertTrue(fixture.repository.clearAllImages(fixture.scope).complete)
        assertFalse(blob.exists())
    }

    @Test
    fun checkedImageClearRetainsOtherScopesAndUnrequestedImages() {
        val cache = ImageDiskCache(temporaryFolder.newFolder("isolated-images"))
        val image = key(63, BrowseImageCategory.Backdrop)
        val unrelated = key(64, BrowseImageCategory.Poster)
        val other = verifiedTestScope("http://other.local", "user-2")
        cache.writeManifestEntry(other, ImageManifestRecord(unrelated, ManifestImageStatus.Ready("other")))
        val otherFile = cache.debugManifestFile(other, unrelated)
        val otherBytes = otherFile.readBytes()
        val current = verifiedTestScope("http://ferrex.local", "user-1")
        val variants = listOf(image) + BackdropImageSize.entries.map { image.copy(backdropSize = it) }
        variants.forEach { cache.writeManifestEntry(current, ImageManifestRecord(it, ManifestImageStatus.Ready("variant"))) }
        cache.writeManifestEntry(current, ImageManifestRecord(unrelated, ManifestImageStatus.Ready("unrelated")))
        val repository = ImageRepository(FakeImageManifestTransport(), cache)
        assertTrue(repository.clearSelectedImages(current, listOf(image)).complete)
        variants.forEach { assertTrue(cache.readManifestEntry(current, it) is ManifestCacheRead.Missing) }
        assertTrue(cache.readManifestEntry(current, unrelated) is ManifestCacheRead.Valid)
        assertTrue(repository.clearAllImages(current).complete)
        assertTrue(otherFile.exists())
        assertTrue(otherBytes.contentEquals(otherFile.readBytes()))
    }

    @Test
    fun corruptManifestCacheIsQuarantinedAndReportedAsRetryable() = runTest {
        val fixture = Fixture()
        val image = key(70, BrowseImageCategory.Poster)
        val manifestFile = fixture.cache.debugManifestFile(fixture.scope, image)
        manifestFile.parentFile?.mkdirs()
        manifestFile.writeText("iid=${image.iid}\ncategory=poster\nstatus=ready\n")
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline"))

        val failed = fixture.repository.resolveImages(fixture.scope, listOf(image))[image] as ImageResolution.Failed

        assertTrue(failed.reason.contains("Corrupt image manifest cache"))
        assertTrue(failed.retryable)
        assertTrue(fixture.cache.quarantinedManifestFiles(fixture.scope).isNotEmpty())
        assertFalse(manifestFile.exists())
    }

    @Test
    fun resolvingUnchangedRecordsLeavesManifestFilesUntouchedAndRewritesChangedOnes() = runTest {
        val fixture = Fixture()
        val categories = BrowseImageCategory.entries
        val keys = (0 until 300).map { index -> key(1_000 + index, categories[index % categories.size]) }
        fun records(changedToken: String? = null) = keys.mapIndexed { index, requestKey ->
            ImageManifestRecord(requestKey, ManifestImageStatus.Ready(if (index == 0 && changedToken != null) changedToken else "token-$index"))
        }
        fixture.transport.result = LibrarySyncResult.Success(records())
        val first = fixture.repository.resolveImages(fixture.scope, keys)
        // An old fixed mtime makes any rewrite (a new renamed file) observable even
        // within the same millisecond.
        val files = keys.map { fixture.cache.debugManifestFile(fixture.scope, it) }
        files.forEach { assertTrue(it.setLastModified(OLD_MTIME)) }
        val bytes = files.map { it.readBytes() }

        val second = fixture.repository.resolveImages(fixture.scope, keys)

        assertEquals(first, second)
        files.forEachIndexed { index, file ->
            assertEquals(OLD_MTIME, file.lastModified())
            assertTrue(bytes[index].contentEquals(file.readBytes()))
        }

        fixture.transport.result = LibrarySyncResult.Success(records(changedToken = "rotated-token"))
        val third = fixture.repository.resolveImages(fixture.scope, keys)

        assertEquals("rotated-token", (third[keys[0]] as ImageResolution.Ready).token)
        assertNotEquals(OLD_MTIME, files[0].lastModified())
        val rotated = fixture.cache.readManifestEntry(fixture.scope, keys[0]) as ManifestCacheRead.Valid
        assertEquals(ManifestImageStatus.Ready("rotated-token"), rotated.record.status)
        files.drop(1).forEach { assertEquals(OLD_MTIME, it.lastModified()) }
        assertEquals(3, fixture.transport.requested.size)
    }

    @Test
    fun retrySkipsIdenticalPendingRecordsButRewritesRetimedAndReadyRecords() = runTest {
        val fixture = Fixture(clockMillis = { 5_000L })
        val same = key(80, BrowseImageCategory.Poster)
        val retimed = key(81, BrowseImageCategory.Poster)
        val ready = key(82, BrowseImageCategory.Backdrop)
        val failed = key(83, BrowseImageCategory.Episode)
        listOf(same, retimed, ready).forEach {
            fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(it, ManifestImageStatus.Pending(1_000)))
        }
        fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(failed, ManifestImageStatus.Failed("missing")))
        val files = listOf(same, retimed, ready, failed).associateWith { fixture.cache.debugManifestFile(fixture.scope, it) }
        files.values.forEach { assertTrue(it.setLastModified(OLD_MTIME)) }
        val sameBytes = files.getValue(same).readBytes()
        val failedBytes = files.getValue(failed).readBytes()
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(
                ImageManifestRecord(same, ManifestImageStatus.Pending(1_000)),
                ImageManifestRecord(retimed, ManifestImageStatus.Pending(2_000)),
                ImageManifestRecord(ready, ManifestImageStatus.Ready("ready-token")),
                ImageManifestRecord(failed, ManifestImageStatus.Failed("missing")),
            ),
        )

        val resolved = fixture.repository.retryPendingOrFailed(fixture.scope, listOf(same, retimed, ready, failed))

        assertEquals(listOf(listOf(same, retimed, ready, failed)), fixture.transport.requested)
        val samePending = resolved[same] as ImageResolution.Pending
        assertEquals(1_000, samePending.retryAfterMillis)
        assertEquals(6_000, samePending.retryAtMillis)
        assertEquals(2_000, (resolved[retimed] as ImageResolution.Pending).retryAfterMillis)
        assertEquals("ready-token", (resolved[ready] as ImageResolution.Ready).token)
        assertEquals("missing", (resolved[failed] as ImageResolution.Failed).reason)
        assertEquals(OLD_MTIME, files.getValue(same).lastModified())
        assertTrue(sameBytes.contentEquals(files.getValue(same).readBytes()))
        assertEquals(OLD_MTIME, files.getValue(failed).lastModified())
        assertTrue(failedBytes.contentEquals(files.getValue(failed).readBytes()))
        assertNotEquals(OLD_MTIME, files.getValue(retimed).lastModified())
        assertNotEquals(OLD_MTIME, files.getValue(ready).lastModified())
        assertEquals(
            ManifestImageStatus.Pending(2_000),
            (fixture.cache.readManifestEntry(fixture.scope, retimed) as ManifestCacheRead.Valid).record.status,
        )
        assertEquals(
            ManifestImageStatus.Ready("ready-token"),
            (fixture.cache.readManifestEntry(fixture.scope, ready) as ManifestCacheRead.Valid).record.status,
        )
    }

    @Test
    fun retryRewritesAnIdenticalRecordWhoseFileWasClearedWhileTheRequestWasInFlight() = runTest {
        val fixture = Fixture(clockMillis = { 5_000L })
        val cleared = key(85, BrowseImageCategory.Poster)
        val kept = key(86, BrowseImageCategory.Poster)
        listOf(cleared, kept).forEach {
            fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(it, ManifestImageStatus.Pending(1_000)))
        }
        val keptFile = fixture.cache.debugManifestFile(fixture.scope, kept)
        assertTrue(keptFile.setLastModified(OLD_MTIME))
        fixture.transport.onFetch = {
            assertTrue(fixture.repository.clearSelectedImages(fixture.scope, listOf(cleared)).complete)
            assertTrue(fixture.cache.readManifestEntry(fixture.scope, cleared) is ManifestCacheRead.Missing)
        }
        fixture.transport.result = LibrarySyncResult.Success(
            listOf(cleared, kept).map { ImageManifestRecord(it, ManifestImageStatus.Pending(1_000)) },
        )

        val resolved = fixture.repository.retryPendingOrFailed(fixture.scope, listOf(cleared, kept))

        assertEquals(1_000, (resolved[cleared] as ImageResolution.Pending).retryAfterMillis)
        // The record read before the request equals the server's, but its file is gone: rewrite.
        assertEquals(
            ManifestImageStatus.Pending(1_000),
            (fixture.cache.readManifestEntry(fixture.scope, cleared) as ManifestCacheRead.Valid).record.status,
        )
        assertEquals(OLD_MTIME, keptFile.lastModified())
    }

    @Test
    fun tornManifestEntryAfterPowerLossIsQuarantinedAndReportedRetryable() = runTest {
        // Manifest entries are renamed into place without fsync, so after power loss
        // the replaced file may be empty or zero-filled. Both must read as Corrupt.
        val fixture = Fixture()
        val empty = key(90, BrowseImageCategory.Poster)
        val zeroed = key(91, BrowseImageCategory.Backdrop)
        listOf(empty, zeroed).forEach {
            fixture.cache.writeManifestEntry(fixture.scope, ImageManifestRecord(it, ManifestImageStatus.Ready("before-power-loss")))
        }
        val emptyFile = fixture.cache.debugManifestFile(fixture.scope, empty).apply { writeBytes(ByteArray(0)) }
        val zeroedFile = fixture.cache.debugManifestFile(fixture.scope, zeroed).apply { writeBytes(ByteArray(length().toInt())) }
        fixture.transport.result = LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline"))

        val resolved = fixture.repository.resolveImages(fixture.scope, listOf(empty, zeroed))

        listOf(empty, zeroed).forEach { requestKey ->
            val failed = resolved[requestKey] as ImageResolution.Failed
            assertTrue(failed.reason.contains("Corrupt image manifest cache"))
            assertTrue(failed.retryable)
        }
        assertEquals(2, fixture.cache.quarantinedManifestFiles(fixture.scope).size)
        assertFalse(emptyFile.exists())
        assertFalse(zeroedFile.exists())

        fixture.transport.result = LibrarySyncResult.Success(
            listOf(empty, zeroed).map { ImageManifestRecord(it, ManifestImageStatus.Ready("refetched")) },
        )
        val retried = fixture.repository.retryPendingOrFailed(fixture.scope, listOf(empty, zeroed))

        assertEquals(listOf(empty, zeroed), fixture.transport.requested.last())
        listOf(empty, zeroed).forEach { requestKey ->
            assertEquals("refetched", (retried[requestKey] as ImageResolution.Ready).token)
            assertTrue(fixture.cache.readManifestEntry(fixture.scope, requestKey) is ManifestCacheRead.Valid)
        }
    }

    @Test
    fun tmdbFallbackRequiresPublicPathAndAllowedProductCopy() {
        assertNull(TmdbImageFallbackPolicy.publicCdnUrl(null, BrowseImageCategory.Poster, productCopyAllowsPublicCdn = true))
        assertNull(TmdbImageFallbackPolicy.publicCdnUrl("/poster.jpg", BrowseImageCategory.Poster, productCopyAllowsPublicCdn = false))
        assertEquals(
            "https://image.tmdb.org/t/p/w342/poster.jpg",
            TmdbImageFallbackPolicy.publicCdnUrl("/poster.jpg", BrowseImageCategory.Poster, productCopyAllowsPublicCdn = true),
        )
    }

    private fun TestScope.controller(fixture: Fixture): ImageResolutionController {
        val repository = ImageRepository(
            fixture.transport, fixture.cache, StandardTestDispatcher(testScheduler), clockMillis = { currentTime },
        )
        return ImageResolutionController(repository, backgroundScope, clockMillis = { currentTime })
    }

    private inner class Fixture(
        clockMillis: () -> Long = { 100L },
    ) {
        val scope = verifiedTestScope("http://ferrex.local", "user-1")
        val cache = ImageDiskCache(temporaryFolder.newFolder("image-cache-${System.nanoTime()}"))
        val transport = FakeImageManifestTransport()
        val repository = ImageRepository(
            transport = transport,
            cache = cache,
            clockMillis = clockMillis,
        )
    }

    private class FakeImageManifestTransport : ImageManifestTransport {
        val requested = mutableListOf<List<ImageRequestKey>>()
        var result: LibrarySyncResult<List<ImageManifestRecord>> = LibrarySyncResult.Success(emptyList())
        /** Runs while the manifest request is "in flight". */
        var onFetch: (() -> Unit)? = null

        override suspend fun fetchManifest(keys: Collection<ImageRequestKey>): LibrarySyncResult<List<ImageManifestRecord>> {
            requested += keys.toList()
            onFetch?.invoke()
            return result
        }
    }

    private fun key(seed: Int, category: BrowseImageCategory): ImageRequestKey =
        ImageRequestKey(UUID(0L, seed.toLong()).toString(), category)

    private fun manifestResponse(vararg records: ImageManifestRecord): ByteArray {
        val builder = FlatBufferBuilder(128 + records.size * 48)
        val offsets = records.map { record ->
            val token = (record.status as? ManifestImageStatus.Ready)?.token?.let(builder::createString)
            val failureReason = (record.status as? ManifestImageStatus.Failed)?.reason?.let(builder::createString)
            ImageManifestEntry.startImageManifestEntry(builder)
            ImageManifestEntry.addStatus(
                builder,
                when (record.status) {
                    is ManifestImageStatus.Ready -> ImageStatus.Ready
                    is ManifestImageStatus.Pending -> ImageStatus.Pending
                    is ManifestImageStatus.Failed -> ImageStatus.Failed
                },
            )
            token?.let { ImageManifestEntry.addToken(builder, it) }
            ImageManifestEntry.addCategory(builder, record.key.category.flatBufferValue)
            if (record.status is ManifestImageStatus.Pending) {
                ImageManifestEntry.addRetryAfterMillis(builder, record.status.retryAfterMillis.toULong())
            }
            failureReason?.let { ImageManifestEntry.addFailureReason(builder, it) }
            val uuid = record.key.iid.toJavaUuidOrNull() ?: error("invalid test uuid")
            ImageManifestEntry.addIid(builder, uuid.toFlatBufferUuid(builder))
            ImageManifestEntry.endImageManifestEntry(builder)
        }.toIntArray()
        val entries = ImageManifestResponse.createEntriesVector(builder, offsets)
        val root = ImageManifestResponse.createImageManifestResponse(builder, entries)
        builder.finish(root)
        return builder.sizedByteArray()
    }

    private fun ByteArray.asFlatBuffer(): ByteBuffer = ByteBuffer.wrap(this).order(ByteOrder.LITTLE_ENDIAN)

    private companion object {
        const val OLD_MTIME = 1_000_000_000L
    }
}
