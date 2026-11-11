package com.ferrex.android.core.image

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import org.junit.Assert.*
import org.junit.Test

class PosterSeedOwnershipTest {
    @Test
    fun cacheInsertionPreservesCoilExtrasAndDoesNotCarryAnOldSeed() {
        val coilExtras = mapOf<String, Any>("coil#is_sampled" to true, "coil#disk_cache_key" to "disk-key")
        val first = posterSeedEntryExtras(coilExtras, 17)
        val memo = first[POSTER_SEED_MEMO_EXTRA] as PosterSeedMemo
        val permit = PosterSeedPermit { true }.also(memo::attach)
        memo.complete(checkNotNull(memo.claim()), PosterSeedMemoValue.Ready(PosterSeed(0xff123456.toInt())))
        val replacement = posterSeedEntryExtras(first, 18)

        assertEquals(coilExtras, first.filterKeys { it != POSTER_SEED_MEMO_EXTRA })
        assertEquals(coilExtras, replacement.filterKeys { it != POSTER_SEED_MEMO_EXTRA })
        assertFalse(coilExtras.containsKey(POSTER_SEED_MEMO_EXTRA))
        val next = replacement[POSTER_SEED_MEMO_EXTRA] as PosterSeedMemo
        assertNotSame(memo, next)
        assertEquals(18, next.bitmapGeneration)
        assertEquals(PosterSeedMemoValue.Idle, next.state.value)
        memo.release(permit)
    }

    @Test
    fun sharedEntryHasOneCalculationAndSurvivesOneOccurrenceDisposing() {
        val memo = PosterSeedMemo(1)
        val first = PosterSeedPermit { true }.also(memo::attach)
        val claim = checkNotNull(memo.claim())
        val second = PosterSeedPermit { true }.also(memo::attach)
        assertEquals(PosterSeedMemoValue.Pending(claim), memo.state.value)
        assertNull(memo.claim())
        memo.release(first)
        assertTrue(memo.current(claim))
        memo.complete(claim, PosterSeedMemoValue.Ready(PosterSeed(0xff123456.toInt())))
        assertTrue(memo.state.value is PosterSeedMemoValue.Ready)
        assertNull(memo.claim())
        memo.release(second)
    }

    @Test
    fun lastDisposalThenNewOccurrenceRejectsThePreviousCompletion() {
        val memo = PosterSeedMemo(1)
        val first = PosterSeedPermit { true }.also(memo::attach)
        val old = checkNotNull(memo.claim())
        memo.release(first)
        val next = PosterSeedPermit { true }.also(memo::attach)
        val current = checkNotNull(memo.claim())
        memo.complete(old, PosterSeedMemoValue.Ready(PosterSeed(0xffff0000.toInt())))
        memo.abandon(old)
        assertEquals(PosterSeedMemoValue.Pending(current), memo.state.value)
        memo.complete(current, PosterSeedMemoValue.Ready(PosterSeed(0xff00ff00.toInt())))
        assertEquals(0xff00ff00.toInt(), (memo.state.value as PosterSeedMemoValue.Ready).seed.argb)
        memo.release(next)
    }

    @Test
    fun authorityOrLoaderRevocationDuringWorkCannotPublishReady() {
        for (revokeAuthority in listOf(true, false)) {
            var authority = true
            var loaderOpen = true
            val memo = PosterSeedMemo(1)
            val permit = PosterSeedPermit { authority && loaderOpen }.also(memo::attach)
            val claim = checkNotNull(memo.claim())
            if (revokeAuthority) authority = false else loaderOpen = false
            assertFalse(memo.current(claim))
            memo.complete(claim, PosterSeedMemoValue.Ready(PosterSeed(0xffffffff.toInt())))
            assertEquals(PosterSeedMemoValue.Idle, memo.state.value)
            memo.release(permit)
        }
    }

    @Test
    fun aNewGrantForTheSameAccountCannotAuthorizeAnOldEpochsCompletion() {
        val scope = verifiedTestScope("http://poster-seed-ownership.test", "poster-owner")
        try {
            val memo = PosterSeedMemo(1)
            val permit = PosterSeedPermit { ContentAccessAuthority.isCurrent(scope) }.also(memo::attach)
            val claim = checkNotNull(memo.claim())
            ContentAccessAuthority.lapse()
            val replacement = verifiedTestScope("http://poster-seed-ownership.test", "poster-owner")
            assertTrue(ContentAccessAuthority.isCurrent(replacement))
            assertFalse(ContentAccessAuthority.isCurrent(scope))
            memo.complete(claim, PosterSeedMemoValue.Ready(PosterSeed(0xffffffff.toInt())))
            assertEquals(PosterSeedMemoValue.Idle, memo.state.value)
            memo.release(permit)
        } finally { ContentAccessAuthority.lapse() }
    }

    @Test
    fun freshEpochAttachingDuringOldWorkCannotTransferItsClaimOrBeCancelledByLateDisposal() {
        val oldScope = verifiedTestScope("http://poster-seed-attach.test", "poster-owner")
        try {
            val memo = PosterSeedMemo(1)
            val oldPermit = PosterSeedPermit { ContentAccessAuthority.isCurrent(oldScope) }.also(memo::attach)
            val oldClaim = checkNotNull(memo.claim())
            ContentAccessAuthority.lapse()
            val currentScope = verifiedTestScope("http://poster-seed-attach.test", "poster-owner")
            assertEquals(oldScope.directoryName, currentScope.directoryName)
            val currentPermit = PosterSeedPermit { ContentAccessAuthority.isCurrent(currentScope) }.also(memo::attach)
            assertFalse(memo.current(oldClaim))
            val currentClaim = checkNotNull(memo.claim())
            assertNotEquals(oldClaim, currentClaim)
            memo.release(oldPermit)
            memo.complete(oldClaim, PosterSeedMemoValue.Ready(PosterSeed(0xffff0000.toInt())))
            memo.abandon(oldClaim)
            assertEquals(PosterSeedMemoValue.Pending(currentClaim), memo.state.value)
            memo.complete(currentClaim, PosterSeedMemoValue.Ready(PosterSeed(0xff00ff00.toInt())))
            assertEquals(0xff00ff00.toInt(), (memo.state.value as PosterSeedMemoValue.Ready).seed.argb)
            memo.release(currentPermit)
        } finally { ContentAccessAuthority.lapse() }
    }

    @Test
    fun completedImmutableSeedCanBeReusedByAFreshCurrentEpochWithoutNewWork() {
        val oldScope = verifiedTestScope("http://poster-seed-ready.test", "poster-owner")
        try {
            val memo = PosterSeedMemo(1)
            val oldPermit = PosterSeedPermit { ContentAccessAuthority.isCurrent(oldScope) }.also(memo::attach)
            val ready = PosterSeedMemoValue.Ready(PosterSeed(0xff123456.toInt()))
            memo.complete(checkNotNull(memo.claim()), ready)
            ContentAccessAuthority.lapse()
            val currentScope = verifiedTestScope("http://poster-seed-ready.test", "poster-owner")
            val currentPermit = PosterSeedPermit { ContentAccessAuthority.isCurrent(currentScope) }.also(memo::attach)
            memo.release(oldPermit)
            assertEquals(ready, memo.state.value)
            assertNull(memo.claim())
            memo.release(currentPermit)
        } finally { ContentAccessAuthority.lapse() }
    }

    @Test
    fun changedSourceAndLateDisposalCannotRetargetTheCurrentOccurrence() {
        val fence = MediaArtRequestFence()
        val first = Any()
        val second = Any()
        val old = listOf(null, "fallback-a", null)
        val current = listOf(null, "fallback-b", null)
        assertTrue(fence.begin(old, first))
        assertTrue(fence.begin(current, second))
        assertFalse(fence.current(old, first))
        assertFalse(fence.current(current, first))
        assertFalse(fence.end(first))
        assertTrue(fence.current(current, second))
        assertFalse(fence.begin(current, second))
        assertTrue(fence.end(second))
        assertFalse(fence.current(current, second))
    }

    @Test
    fun aNewOccurrenceOfTheSameSourceRejectsOldCallbacks() {
        val fence = MediaArtRequestFence()
        val source = listOf("same-key", "same-url", "same-token")
        val old = Any()
        val next = Any()
        fence.begin(source, old)
        fence.begin(source, next)
        assertFalse(fence.current(source, old))
        assertFalse(fence.end(old))
        assertTrue(fence.current(source, next))
    }

    @Test
    fun parentPaintRequiresCurrentKeyManifestAndActualSource() {
        val key = ImageRequestKey("poster-a", BrowseImageCategory.Poster)
        val ready = ImageResolution.Ready(key, "blob-a", "token-a")
        val seed = PosterSeed(0xff123456.toInt())
        val snapshot = MediaArtImageSnapshot(key, ready, MediaArtDecodeStatus.Decoded, seed,
            PosterSeedStatus.Ready, sourceUrl = "blob-a")
        assertEquals(seed, snapshot.posterSeedFor(key, ready, "blob-a"))
        assertNull(snapshot.posterSeedFor(key.copy(iid = "poster-b"), ready, "blob-a"))
        assertNull(snapshot.posterSeedFor(key, ready.copy(token = "token-b"), "blob-a"))
        assertNull(snapshot.posterSeedFor(key, ready, "blob-b"))
        assertNull(snapshot.posterSeedFor(key, ready, null))
    }

    @Test
    fun unprojectedOrPendingFallbackNeverBorrowsAnotherUrlsSeed() {
        val seed = PosterSeed(0xff123456.toInt())
        val key = ImageRequestKey("poster-a", BrowseImageCategory.Poster)
        val pending = ImageResolution.Pending(key, 1000, 1000)
        for (manifest in listOf(null, pending)) {
            val snapshot = MediaArtImageSnapshot(manifest?.key, manifest, MediaArtDecodeStatus.Decoded,
                seed, PosterSeedStatus.Ready, sourceUrl = "fallback-a")
            assertEquals(seed, snapshot.posterSeedFor(manifest?.key, manifest, "fallback-a"))
            assertNull(snapshot.posterSeedFor(manifest?.key, manifest, "fallback-b"))
            assertNull(snapshot.posterSeedFor(manifest?.key, manifest, null))
        }
    }
}
