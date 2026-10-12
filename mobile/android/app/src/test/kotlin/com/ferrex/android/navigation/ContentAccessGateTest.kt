package com.ferrex.android.navigation

import android.app.Application
import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.core.contentaccess.LeaseTestClock
import com.ferrex.android.core.contentaccess.leaseTestSnapshot
import com.ferrex.android.core.contentaccess.leaseTestState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.time.Instant
import java.util.UUID

/** Real production-gate Composition/StateFlow/lifetime behavior, without an Activity or app startup. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class ContentAccessGateTest {
    private val server = "https://server.test/Ferrex"
    private val user = UUID.randomUUID().toString()
    private val authenticated = SessionState.Authenticated(server, CurrentUser(user, "Viewer"), false,
        sessionKey = "fixed-session", loginGeneration = "fixed-login")

    private fun grant() = ContentAccessSnapshot(user, UUID.randomUUID().toString(), 1, 1, listOf("library"),
        Instant.now().minusSeconds(60).toString(), Instant.now().plusSeconds(600).toString())

    @Test fun delayedAuthorityGrantAloneLeavesReconnectAndRevocationOrOtherAccountClosesHome() = runTest {
        ContentAccessAuthority.beginSession(server, user)
        val grant = grant()
        try {
            GateComposition(this, authenticated, ContentAccessAuthority.state).use { gate ->
                assertEquals("reconnect", gate.screen)
                assertTrue(gate.activeHomes.isEmpty())
                // No new session, setContent, navigation, callback or unrelated mutable state.
                assertTrue(ContentAccessAuthority.observe(server, user, grant))
                gate.drain()
                assertEquals("home", gate.screen)
                assertEquals(setOf(1), gate.activeHomes)

                ContentAccessAuthority.revoke()
                gate.drain()
                assertEquals("reconnect", gate.screen)
                assertTrue(gate.activeHomes.isEmpty())
                assertEquals(listOf(1), gate.disposedHomes)

                val other = UUID.randomUUID().toString()
                ContentAccessAuthority.beginSession(server, other)
                assertTrue(ContentAccessAuthority.observe(server, other, grant.copy(accountId = other)))
                gate.drain()
                assertEquals("reconnect", gate.screen)
                assertTrue(gate.activeHomes.isEmpty())

                ContentAccessAuthority.beginSession(server, user)
                assertTrue(ContentAccessAuthority.observe(server, user, grant))
                gate.drain()
                assertEquals("home", gate.screen)
                assertEquals(setOf(2), gate.activeHomes)
            }
        } finally {
            ContentAccessAuthority.beginSession(null, null)
        }
    }

    @Test fun mismatchedOrExpiredAuthorityEmissionCannotKeepAuthenticatedContentComposed() = runTest {
        val valid = ContentAccessState(server, user, grant(), 1)
        val authorities = MutableStateFlow(ContentAccessState(server, user))
        val rejected = listOf(
            valid.copy(serverUrl = "https://other.test/Ferrex"),
            valid.copy(userId = "other", snapshot = valid.snapshot!!.copy(accountId = "other")),
            valid.copy(snapshot = valid.snapshot!!.copy(accountId = "other")),
            valid.copy(snapshot = valid.snapshot!!.copy(verifiedAt = Instant.now().minusSeconds(600).toString(),
                expiresAt = Instant.now().minusSeconds(1).toString())),
        )
        GateComposition(this, authenticated, authorities).use { gate ->
            rejected.forEachIndexed { index, denied ->
                authorities.value = valid.copy(epoch = index * 2L + 1)
                gate.drain()
                assertEquals("home", gate.screen)
                assertEquals(1, gate.activeHomes.size)
                authorities.value = denied.copy(epoch = index * 2L + 2)
                gate.drain()
                assertEquals("reconnect", gate.screen)
                assertTrue(gate.activeHomes.isEmpty())
            }
        }
    }

    @Test fun epochOrGrantKeyReplacementDisposesHomeButSameGrantRefreshRetainsIt() = runTest {
        val initial = ContentAccessState(server, user, grant(), 1)
        val authorities = MutableStateFlow(initial)
        GateComposition(this, authenticated, authorities).use { gate ->
            assertEquals(setOf(1), gate.activeHomes)
            authorities.value = initial.copy(snapshot = initial.snapshot!!.copy(
                expiresAt = Instant.now().plusSeconds(700).toString()))
            gate.drain()
            assertEquals(setOf(1), gate.activeHomes)
            assertTrue(gate.disposedHomes.isEmpty())

            authorities.value = authorities.value.copy(epoch = 2)
            gate.drain()
            assertEquals(setOf(2), gate.activeHomes)
            assertEquals(listOf(1), gate.disposedHomes)
            authorities.value = authorities.value.copy(snapshot = authorities.value.snapshot!!.copy(policyRevision = 2))
            gate.drain()
            assertEquals(setOf(3), gate.activeHomes)
            assertEquals(listOf(1, 2), gate.disposedHomes)
        }
    }

    @Test fun v2GrantUsesElapsedValidityAndActualExpiryEmissionDisposesHome() = runTest {
        val clock = LeaseTestClock()
        val grant = leaseTestSnapshot(user)
        val verified = leaseTestState(clock, grant, server, authenticated.sessionKey, authenticated.loginGeneration)
        assertFalse(grant.currentAt(clock.wall.toEpochMilli()))
        ContentAccessAuthority.beginSession(server, user, authenticated.sessionKey, authenticated.loginGeneration)
        try {
            assertTrue(ContentAccessAuthority.observeVerified(server, user, verified.verification!!, ContentAccessAuthority.state.value.epoch))
            GateComposition(this, authenticated, ContentAccessAuthority.state).use { gate ->
                assertEquals("home", gate.screen)
                clock.elapsed += 20_000_000_000L
                assertTrue(ContentAccessAuthority.expire())
                gate.drain()
                assertEquals("reconnect", gate.screen)
                assertEquals(listOf(1), gate.disposedHomes)
            }
        } finally { ContentAccessAuthority.beginSession(null, null) }
    }

    private class GateComposition(
        private val scope: TestScope,
        session: SessionState.Authenticated,
        authorities: StateFlow<ContentAccessState>,
    ) : AutoCloseable {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        private var nextHome = 0
        var screen = "pending"
            private set
        val activeHomes = mutableSetOf<Int>()
        val disposedHomes = mutableListOf<Int>()

        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent {
                ContentAccessGate(session.serverUrl, session.user.id, authorities = authorities,
                    unavailable = { SideEffect { screen = "reconnect" } }) {
                    val instance = remember { ++nextHome }
                    DisposableEffect(instance) {
                        activeHomes.add(instance)
                        onDispose { activeHomes.remove(instance); disposedHomes.add(instance) }
                    }
                    SideEffect { screen = "home" }
                }
            }
            drain()
        }

        fun drain() {
            repeat(2) {
                scope.runCurrent() // Flow collection writes Compose state.
                Snapshot.sendApplyNotifications()
                scope.runCurrent() // The recomposer awaits its next frame.
                clock.sendFrame(++frame * 16_666_667L)
                scope.runCurrent() // Apply the actual branch and its effects.
            }
        }

        override fun close() {
            composition.dispose()
            recomposer.close()
            scope.runCurrent()
        }
    }

    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
