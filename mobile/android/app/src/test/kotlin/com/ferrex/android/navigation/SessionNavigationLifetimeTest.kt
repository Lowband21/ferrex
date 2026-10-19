package com.ferrex.android.navigation

import android.app.Application
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Spacer
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.api.SetupStatus
import com.ferrex.android.core.auth.AuthConnectionHealth
import com.ferrex.android.core.auth.RecoverableFailureReason
import com.ferrex.android.core.auth.SessionState
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.LooperMode
import java.time.Duration

/** Real session navigation, root Back and held screen-owned work in a production NavHost.
 * Same-route metadata preserves entry/work; session-route replacement disposes the old leaf.
 * This isolates navigation/lifetime behavior, not native HTTP/parse/persistence timing.
 */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@LooperMode(LooperMode.Mode.PAUSED)
class SessionNavigationLifetimeTest {
    @Test fun authenticatedRootBackExitsWithoutRevealingBootstrapLoading() {
        Harness(startAuthenticated = true).use { h ->
            val authenticated = h.sessions.value
            h.systemBack()
            h.frames(60)
            assertTrue(
                "Root Back must exit the Activity; destination=${h.nav.currentDestination?.route}",
                h.isFinishing,
            )
            assertNotEquals(FerrexRoutes.LOADING, h.nav.currentDestination?.route)
            assertSame(authenticated, h.sessions.value)
        }
    }

    @Test fun authenticatedMetadataUpdateRetainsHomeAndItsHeldOperation() {
        Harness(startAuthenticated = true).use { h ->
            val original = h.nav.currentBackStackEntry!!.id
            val operation = h.start()
            h.framesUntil { h.entered.isCompleted }
            val authenticated = h.sessions.value as SessionState.Authenticated
            h.sessions.value = authenticated.copy(connectionHealth = AuthConnectionHealth.Probing,
                offlineReason = RecoverableFailureReason.ServerUnreachable)
            h.frames(60)
            assertEquals(FerrexRoutes.HOME, h.nav.currentDestination?.route)
            assertEquals(original, h.nav.currentBackStackEntry!!.id)
            assertFalse(h.disposedEntries.contains(original))
            assertFalse(operation.isCancelled)
            h.release.complete(Unit)
            h.framesUntil { operation.isCompleted }
            assertEquals(1, h.followUpCalls)
        }
    }

    @Test fun authenticationRouteReplacementDisposesHomeAndStillReachesActualLoading() {
        Harness(startAuthenticated = true).use { h ->
            val original = h.nav.currentBackStackEntry!!.id
            val operation = h.start()
            h.framesUntil { h.entered.isCompleted }
            h.sessions.value = SessionState.NeedsLogin(h.server)
            h.framesUntil { h.nav.currentDestination?.route == FerrexRoutes.LOGIN &&
                operation.isCancelled && h.disposedEntries.contains(original) }
            assertNull(h.nav.previousBackStackEntry)

            h.sessions.value = SessionState.RecoverableFailure(h.server, RecoverableFailureReason.ValidationUnavailable)
            h.framesUntil { h.nav.currentDestination?.route == FerrexRoutes.RECOVERY }
            h.frames(60)
            assertNull(h.nav.previousBackStackEntry)

            h.sessions.value = SessionState.Loading
            h.framesUntil { h.nav.currentDestination?.route == FerrexRoutes.LOADING }
            h.frames(60)
            assertNull(h.nav.previousBackStackEntry)
            h.release.complete(Unit)
            h.frames(10)
            assertEquals(0, h.followUpCalls)
        }
    }

    @Test fun sameRouteMetadataUpdateRetainsLoginAndItsHeldOperation() {
        Harness().use { h ->
            val original = h.nav.currentBackStackEntry!!.id
            val operation = h.start()
            h.framesUntil { h.entered.isCompleted }
            // AuthManager.loginWithPassword makes exactly this replacement before its API call.
            h.sessions.value = SessionState.NeedsLogin(h.server)
            h.frames(60)
            assertEquals(FerrexRoutes.LOGIN, h.nav.currentDestination?.route)
            assertEquals(original, h.nav.currentBackStackEntry!!.id)
            assertFalse(h.disposedEntries.contains(original))
            assertFalse(operation.isCancelled)
            h.release.complete(Unit)
            h.framesUntil { operation.isCompleted }
            assertEquals(1, h.followUpCalls)
        }
    }

    @Test fun connectLoadingTransitionDisposesServerAndCancelsItsHeldOperation() {
        Harness(startAtServer = true).use { h ->
            val original = h.nav.currentBackStackEntry!!.id
            val operation = h.start()
            h.framesUntil { h.entered.isCompleted }
            // connectToServer publishes Loading before awaiting its persistence receipt.
            h.sessions.value = SessionState.Loading
            h.framesUntil { operation.isCancelled && h.disposedEntries.contains(original) }
            assertEquals(FerrexRoutes.LOADING, h.nav.currentDestination?.route)
            h.release.complete(Unit)
            h.frames(10)
            assertEquals(0, h.followUpCalls)
        }
    }

    @Test fun equalLoginSessionRetainsEntryAndAllowsHeldOperationToContinue() {
        Harness().use { h ->
            val original = h.nav.currentBackStackEntry!!.id
            val operation = h.start()
            h.framesUntil { h.entered.isCompleted }
            h.sessions.value = h.initial.copy()
            h.frames(60)
            assertEquals(original, h.nav.currentBackStackEntry!!.id)
            assertFalse(operation.isCancelled)
            assertFalse(h.disposedEntries.contains(original))
            h.release.complete(Unit)
            h.framesUntil { operation.isCompleted }
            assertEquals(1, h.followUpCalls)
        }
    }

    private class Harness(
        private val startAtServer: Boolean = false,
        private val startAuthenticated: Boolean = false,
    ) : AutoCloseable {
        val server = "http://fixture.invalid"
        val initial = SessionState.NeedsLogin(server, setupStatus = SetupStatus())
        val sessions = MutableStateFlow<SessionState>(when {
            startAuthenticated -> SessionState.Authenticated(server, CurrentUser("viewer", "Viewer"), false,
                sessionKey = "runtime", loginGeneration = "login")
            startAtServer -> SessionState.NoServer()
            else -> initial
        })
        val disposedEntries = mutableSetOf<String>()
        val entered = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        var followUpCalls = 0
        lateinit var nav: NavHostController
        lateinit var start: () -> Job
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup().visible()
        private val activity = controller.get()
        init {
            activity.setContent {
                val state by sessions.collectAsState()
                val navigation = rememberNavController()
                SideEffect { nav = navigation }
                NavHost(navigation, startDestination = FerrexRoutes.LOADING) {
                    composable(FerrexRoutes.LOADING) { Spacer(Modifier) }
                    composable(FerrexRoutes.SERVER) { entry -> HeldEntry(entry.id) }
                    composable(FerrexRoutes.LOGIN) { entry -> HeldEntry(entry.id) }
                    composable(FerrexRoutes.HOME) { entry -> HeldEntry(entry.id) }
                    composable(FerrexRoutes.RECOVERY) { entry -> HeldEntry(entry.id) }
                }
                SessionNavigationEffect(state, navigation)
            }
            val route = when {
                startAuthenticated -> FerrexRoutes.HOME
                startAtServer -> FerrexRoutes.SERVER
                else -> FerrexRoutes.LOGIN
            }
            framesUntil { ::nav.isInitialized && ::start.isInitialized && nav.currentDestination?.route == route }
            frames(60) // Finish the initial NavHost transition before holding the operation.
        }
        val isFinishing get() = activity.isFinishing
        fun systemBack() = activity.onBackPressedDispatcher.onBackPressed()
        @Composable
        private fun HeldEntry(entryId: String) {
            val screenScope = rememberCoroutineScope()
            DisposableEffect(entryId) { onDispose { disposedEntries += entryId } }
            SideEffect {
                start = {
                    screenScope.launch {
                        entered.complete(Unit)
                        release.await()
                        followUpCalls++
                    }
                }
            }
            Spacer(Modifier)
        }
        fun frames(count: Int) = repeat(count) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16)) }
        fun framesUntil(predicate: () -> Boolean) {
            repeat(180) {
                if (predicate()) return
                frames(1)
            }
            assertTrue("Bounded real-NavHost condition did not arrive", predicate())
        }
        override fun close() {
            release.complete(Unit)
            controller.pause().stop().destroy()
            frames(2)
        }
    }
}
