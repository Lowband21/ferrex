package com.ferrex.android.core.tvfocus

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.contentaccess.beginSession
import com.ferrex.android.core.contentaccess.observe
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.NoServerReason
import com.ferrex.presentation.core.OutageCause
import com.ferrex.presentation.core.SignedOutReason
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TvAuthRecoveryPolicyTest {
    @Test
    fun collectionAuthorityRetainsVerifiedGrantAndSessionIdentity() {
        val user = java.util.UUID.randomUUID().toString()
        val scope = com.ferrex.android.core.contentaccess.verifiedTestScope("https://tv.test/Ferrex/", user)
        val admitted = com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(scope.canonicalServerUrl, user, "session-a")!!
        assertEquals(scope.canonicalServerUrl, admitted.serverUrl)
        assertEquals(scope.authorizationKey, admitted.contentAccessKey)
        assertEquals(scope.authorizationEpoch, admitted.contentAccessEpoch)
        assertTrue(admitted.contentAccessKey != null)
        assertTrue(admitted.contentAccessEpoch > 0)
        // This is the prior TV constructor: it must not match a controller's verified binding.
        assertFalse(admitted == com.ferrex.android.core.collections.CollectionAuthority(scope.canonicalServerUrl, user, "session-a"))
        assertFalse(admitted == com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(scope.canonicalServerUrl, user, "session-b"))
        assertNull(com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession("https://other.test", user, "session-a"))
        assertNull(com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(scope.canonicalServerUrl, "other-user", "session-a"))
    }

    @Test
    fun collectionAuthorityIsAbsentBeforeVerificationAndAfterRevocation() {
        val user = java.util.UUID.randomUUID().toString()
        val url = "https://unverified-tv.test"
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.beginSession(url, user)
        assertNull(com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session"))
        com.ferrex.android.core.contentaccess.verifiedTestScope(url, user)
        val verified = com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session")!!
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.lapse()
        assertNull(com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session"))
        // Restoring the same grant bytes cannot revive a captured pre-revocation authority.
        com.ferrex.android.core.contentaccess.verifiedTestScope(url, user)
        val replacement = com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session")!!
        assertFalse(verified == replacement)
        assertTrue(replacement.contentAccessEpoch > verified.contentAccessEpoch)
    }

    @Test
    fun collectionAuthorityRejectsStalePolicyAndPreviousAccountBinding() {
        val user = java.util.UUID.randomUUID().toString()
        val url = "https://stale-tv.test"
        com.ferrex.android.core.contentaccess.verifiedTestScope(url, user)
        val before = com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session")!!
        val oldSnapshot = com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.value.snapshot!!
        assertTrue(com.ferrex.android.core.contentaccess.ContentAccessAuthority.observe(url, user,
            oldSnapshot.copy(policyRevision = oldSnapshot.policyRevision + 1)))
        val after = com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session")!!
        assertFalse(before == after)
        assertFalse(before.contentAccessKey == after.contentAccessKey)
        assertTrue(after.contentAccessEpoch > before.contentAccessEpoch)
        assertEquals(after, com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session"))
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.beginSession(url, "other-account")
        assertNull(com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session"))
    }
}
