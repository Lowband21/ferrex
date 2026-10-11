package com.ferrex.android.core.tvfocus

import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.auth.LoginRequiredReason
import com.ferrex.android.core.auth.NoServerReason
import com.ferrex.android.core.auth.RecoverableFailureReason
import com.ferrex.android.core.auth.SessionState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TvAuthRecoveryPolicyTest {
    @Test
    fun initialAuthFocusTargetsReachableFieldsOrRecoveryActions() {
        assertEquals(TvAuthFocusTarget.ServerUrl, TvAuthRecoveryPolicy.initialServerFocusTarget())
        assertEquals(
            TvAuthFocusTarget.Username,
            TvAuthRecoveryPolicy.initialLoginFocusTarget(isFatal = false),
        )
        assertEquals(
            TvAuthFocusTarget.RecoveryActions,
            TvAuthRecoveryPolicy.initialLoginFocusTarget(isFatal = true),
        )
    }

    @Test
    fun failedConnectAndLoginRestoreSafeFocusableFields() {
        assertEquals(
            TvAuthFocusTarget.ServerUrl,
            TvAuthRecoveryPolicy.afterServerConnectResult(succeeded = false),
        )
        assertNull(TvAuthRecoveryPolicy.afterServerConnectResult(succeeded = true))
        assertEquals(
            TvAuthFocusTarget.Username,
            TvAuthRecoveryPolicy.afterLoginResult(succeeded = false, username = "", password = "secret"),
        )
        assertEquals(
            TvAuthFocusTarget.Password,
            TvAuthRecoveryPolicy.afterLoginResult(succeeded = false, username = "grayson", password = ""),
        )
        assertEquals(
            TvAuthFocusTarget.Password,
            TvAuthRecoveryPolicy.afterLoginResult(succeeded = false, username = "grayson", password = "bad"),
        )
        assertNull(
            TvAuthRecoveryPolicy.afterLoginResult(succeeded = true, username = "grayson", password = "secret"),
        )
    }

    @Test
    fun backIsConsumedOnlyForTvAuthAndRecoveryStates() {
        assertFalse(TvAuthRecoveryPolicy.consumesBack(SessionState.Loading))
        assertTrue(
            TvAuthRecoveryPolicy.consumesBack(SessionState.NoServer(NoServerReason.FirstInstall)),
        )
        assertTrue(
            TvAuthRecoveryPolicy.consumesBack(
                SessionState.NeedsLogin("http://ferrex.local", LoginRequiredReason.NoSavedSession),
            ),
        )
        assertTrue(
            TvAuthRecoveryPolicy.consumesBack(
                SessionState.RecoverableFailure(
                    "http://ferrex.local",
                    RecoverableFailureReason.ServerUnreachable,
                ),
            ),
        )
        assertFalse(
            TvAuthRecoveryPolicy.consumesBack(
                SessionState.Authenticated(
                    serverUrl = "http://ferrex.local",
                    user = CurrentUser(id = "user-1", username = "grayson"),
                    requiresPinSetup = false,
                ),
            ),
        )
    }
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
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.revoke()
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
        assertFalse(com.ferrex.android.core.contentaccess.ContentAccessAuthority.observe(url, user, oldSnapshot))
        assertEquals(after, com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session"))
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.beginSession(url, "other-account")
        assertNull(com.ferrex.android.core.collections.CollectionAuthority.fromVerifiedSession(url, user, "session"))
    }
}
