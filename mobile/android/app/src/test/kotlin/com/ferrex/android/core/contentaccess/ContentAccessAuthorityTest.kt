package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.AuthInterceptor
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageDiskCache
import com.ferrex.android.core.image.ImageManifestRecord
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ManifestCacheRead
import com.ferrex.android.core.image.ManifestImageStatus
import com.ferrex.android.core.library.LibraryDiskCache
import com.ferrex.android.core.library.ServerCacheScope
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.time.Instant
import java.util.UUID

class ContentAccessAuthorityTest {
    @get:Rule val directory = TemporaryFolder()

    @Test fun actualCachedLibraryAndArtBytesCloseOnKnownRevocationAndCannotBeReboundByStaleSnapshot() {
        val url = "https://server.test/Ferrex"
        val user = UUID.randomUUID().toString()
        val allowed = UUID.randomUUID().toString()
        val hidden = UUID.randomUUID().toString()
        val libraries = LibraryDiskCache(directory.newFolder("libraries"))
        val images = ImageDiskCache(directory.newFolder("images"))
        val initial = ServerCacheScope.from(url, user)
        assertNull(libraries.readLibraryList(initial))
        assertThrows(IllegalStateException::class.java) { libraries.writeLibraryList(initial, "private".toByteArray()) }
        val scope = verifiedTestScope(url, user, listOf(allowed))
        val snapshot = ContentAccessAuthority.state.value.snapshot!!
        libraries.writeLibraryList(scope, "private list".toByteArray())
        libraries.writeMovieBatch(scope, allowed, 1, 1, "private catalog".toByteArray())
        val key = ImageRequestKey(UUID.randomUUID().toString(), BrowseImageCategory.Poster)
        images.writeManifestEntry(scope, ImageManifestRecord(key, ManifestImageStatus.Ready("private-token")))
        assertNotNull(libraries.readLibraryList(scope))
        assertEquals(1, libraries.readMovieBatchPayloads(scope, allowed).size)
        assertTrue(images.readManifestEntry(scope, key) is ManifestCacheRead.Valid)
        assertThrows(IllegalStateException::class.java) { libraries.writeMovieBatch(scope, hidden, 1, 1, byteArrayOf(1)) }
        val revoked = snapshot.copy(policyRevision = 2, permittedLibraryIds = emptyList())
        assertTrue(ContentAccessAuthority.observe(url, user, revoked))
        assertNull(libraries.readLibraryList(scope))
        assertTrue(libraries.readMovieBatchPayloads(scope, allowed).isEmpty())
        assertTrue(images.readManifestEntry(scope, key) is ManifestCacheRead.Missing)
        assertFalse(ContentAccessAuthority.observe(url, user, snapshot))
        val replacement = ServerCacheScope.from(url, user)
        assertNotEquals(scope.directoryName, replacement.directoryName)
        assertNull(libraries.readLibraryList(replacement))
        assertThrows(IllegalStateException::class.java) { libraries.writeLibraryList(scope, "late private write".toByteArray()) }
        ContentAccessAuthority.beginSession(url, UUID.randomUUID().toString())
        assertFalse(ContentAccessAuthority.isCurrent(replacement))
    }

    @Test fun logoutClosesCachedBytesAndSameAccountLoginCannotAdoptAnEarlierRefresh() {
        val interceptor = AuthInterceptor()
        interceptor.setAccessToken("first-session")
        val scope = verifiedTestScope("https://aba.test", UUID.randomUUID().toString())
        val cache = LibraryDiskCache(directory.newFolder("session-epoch"))
        cache.writeLibraryList(scope, "private previous-session list".toByteArray())
        val epoch = interceptor.sessionEpoch
        assertTrue(interceptor.setRefreshedAccessToken("rotated-token", epoch))
        assertNull(cache.readLibraryList(scope)) // Bearer replacement closes the old credential-bound grant.
        interceptor.clearAccessToken()
        interceptor.setAccessToken("rotated-token")
        assertFalse(interceptor.setRefreshedAccessToken("late-refresh", epoch))
        assertNull(cache.readLibraryList(scope))
        assertEquals("rotated-token", interceptor.accessToken)
    }

    @Test fun v2LeaseClosesRealCachedBytesAndRouteAtOneElapsedDeadlineWithWrongWall() {
        val user = UUID.randomUUID().toString()
        val url = "https://lease-cache.test"
        val clock = LeaseTestClock()
        val snapshot = leaseTestSnapshot(user)
        val state = leaseTestState(clock, snapshot, server = url)
        ContentAccessAuthority.beginSession(url, user, "session", "login")
        try {
            assertTrue(ContentAccessAuthority.observeVerified(url, user, state.verification!!, ContentAccessAuthority.state.value.epoch))
            val scope = ServerCacheScope.from(url, user)
            val cache = LibraryDiskCache(directory.newFolder("lease-deadline"))
            cache.writeLibraryList(scope, "authorized bytes".toByteArray())
            val session = com.ferrex.android.core.auth.SessionState.Authenticated(url,
                com.ferrex.android.core.api.CurrentUser(user, "Fixture"), false, sessionKey = "session", loginGeneration = "login")
            assertNotNull(cache.readLibraryList(scope))
            assertNotNull(com.ferrex.android.navigation.RouteRestoreBinding.current(session, ContentAccessAuthority.state.value, Long.MIN_VALUE))
            clock.elapsed += 20_000_000_000L
            assertNull(cache.readLibraryList(scope))
            assertNull(com.ferrex.android.navigation.RouteRestoreBinding.current(session, ContentAccessAuthority.state.value, Long.MIN_VALUE))
            assertTrue(ContentAccessAuthority.expire())
            assertTrue(ContentAccessAuthority.state.value.v2Established)
            assertFalse(ContentAccessAuthority.observe(url, user, snapshot))
        } finally { ContentAccessAuthority.beginSession(null, null) }
    }

    @Test fun verificationExpiresAt24HoursAndServerPathIdentityRemainsDistinct() {
        val user = UUID.randomUUID().toString()
        val scope = verifiedTestScope("https://server.test/Ferrex", user)
        val snapshot = ContentAccessAuthority.state.value.snapshot!!
        val verified = Instant.parse(snapshot.verifiedAt).toEpochMilli()
        assertTrue(snapshot.currentAt(verified + ContentAccessSnapshot.MAX_VERIFICATION_MILLIS - 1))
        assertFalse(snapshot.currentAt(verified + ContentAccessSnapshot.MAX_VERIFICATION_MILLIS))
        assertFalse(ContentAccessAuthority.observe(scope.canonicalServerUrl, user,
            snapshot.copy(verifiedAt = Instant.now().minusSeconds(24 * 60 * 60).toString(), expiresAt = Instant.now().minusSeconds(1).toString())))
        assertNotEquals(scope.directoryName, ServerCacheScope.from("https://server.test/ferrex", user).directoryName)
        val deadline = Instant.now().plusMillis(250)
        assertTrue(ContentAccessAuthority.observe(scope.canonicalServerUrl, user,
            snapshot.copy(verifiedAt = deadline.minusSeconds(24 * 60 * 60).toString(), expiresAt = deadline.toString())))
        val cache = LibraryDiskCache(directory.newFolder("expiring"))
        cache.writeLibraryList(scope, "verified cached list".toByteArray())
        assertNotNull(cache.readLibraryList(scope))
        Thread.sleep(300)
        assertNull(cache.readLibraryList(scope))
        assertTrue(ContentAccessAuthority.expire())
        assertFalse(ContentAccessAuthority.isCurrent(scope))
    }
}
