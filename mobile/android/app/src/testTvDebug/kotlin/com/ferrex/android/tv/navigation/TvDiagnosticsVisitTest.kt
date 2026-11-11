package com.ferrex.android.tv.navigation

import android.app.Application
import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.connection.testView
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
import com.ferrex.presentation.core.SignedOutReason
import com.ferrex.android.tv.ui.TvDiagnosticsExportPhase
import com.ferrex.android.tv.ui.TvDiagnosticsExportSaver
import com.ferrex.android.tv.ui.TvDiagnosticsExportState
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Real Compose saved-state registration and reconstruction around the production visit owner. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvDiagnosticsVisitTest {
    private fun session(server: String = "https://original.invalid", user: String = "original-user", epoch: ULong = 1uL,
                        login: String = "fixture-login-generation", online: Boolean = true, requiresPinSetup: Boolean = true) =
        testSession(server, CurrentUser(user, "fixture-viewer"), epoch, login, online, requiresPinSetup)
    private val original = session()

    @Test fun sameAuthorityRestoresOpenReportAndBackKeepsTheCallerComposed() = runTest {
        val saved = Runtime(this, original).use { live ->
            live.open.value = true; live.drain()
            live.setReport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.SharingReturned, "report.zip"))
            live.drain()
            live.save()
        }

        Runtime(this, session(online = false, requiresPinSetup = false), saved).use { restored ->
            assertTrue(restored.open.value)
            assertEquals("report.zip", restored.report?.fileName)
            assertEquals(TvDiagnosticsExportPhase.SharingReturned, restored.report?.phase)
            val caller = restored.caller
            restored.open.value = false; restored.drain() // Same callback as Diagnostics Back.
            assertSame(caller, restored.caller)
            assertNull(restored.report)
        }
    }

    @Test fun everyChangedAuthorityRejectsRestoredVisitBeforeShowingItsReport() = runTest {
        val saved = Runtime(this, original).use { live ->
            live.open.value = true; live.drain()
            live.setReport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.SharingReturned, "old-authority.zip"))
            live.drain(); live.save()
        }
        val changed = listOf(
            session(server = "https://changed.invalid"),
            session(user = "changed-user"),
            session(epoch = 2uL),
            session(login = "changed-login"),
            testView(ConnectionState.SignedOut(original.serverUrl, SignedOutReason.NO_SESSION)),
            testView(ConnectionState.Connecting(null)),
        )
        changed.forEach { authority ->
            Runtime(this, authority, saved).use { restored ->
                assertFalse("Restored a visit for $authority", restored.open.value)
                assertNull(restored.report)
                if (authority is SignedInSession) {
                    restored.open.value = true; restored.drain()
                    assertEquals("", restored.report?.fileName) // A manually opened new visit is fresh.
                }
            }
        }
    }

    @Test fun liveAuthorityChangeClosesVisitWhileMetadataAndCallerStayStable() = runTest {
        Runtime(this, original).use { live ->
            val caller = live.caller
            live.open.value = true; live.drain()
            live.session = session(online = false)
            live.drain()
            assertTrue(live.open.value)
            assertSame(caller, live.caller)

            listOf(
                session(server = "https://changed.invalid"),
                session(user = "changed-user"),
                session(epoch = 2uL),
                session(login = "changed-login"),
                testView(ConnectionState.SignedOut(original.serverUrl, SignedOutReason.NO_SESSION)),
            ).forEach { changed ->
                live.session = original; live.drain()
                live.open.value = true; live.drain()
                live.session = changed; live.drain()
                assertFalse(live.open.value)
                assertNull(live.report)
                assertSame(caller, live.caller)
            }
        }
    }

    @Test fun savedVisitContainsOnlyOpaqueAuthorityAndPresentationValues() = runTest {
        Runtime(this, original).use { live ->
            live.open.value = true; live.drain()
            val values = flatten(live.save())
            val stamp = stampOf(original)
            assertTrue(stamp.matches(Regex("[0-9a-f]{64}")))
            assertTrue(values.contains(stamp))
            assertTrue(values.contains(true))
            listOf(original.serverUrl, original.user.id, original.sessionKey, original.loginGeneration).forEach {
                assertFalse(values.contains(it))
            }
        }
    }

    /** The stamp the nav graph takes from the lifecycle's view and the bound session. */
    private companion object {
        fun stampOf(value: Any?): String = when (value) {
            is SignedInSession -> diagnosticsAuthorityStamp(value.view, value)
            is ConnectionView -> diagnosticsAuthorityStamp(value, null)
            else -> diagnosticsAuthorityStamp(null, null)
        }
    }

    private fun flatten(value: Any?): List<Any?> = when (value) {
        is State<*> -> flatten(value.value)
        is Map<*, *> -> value.values.flatMap(::flatten)
        is List<*> -> value.flatMap(::flatten)
        else -> listOf(value)
    }

    private class Runtime(
        private val scope: TestScope,
        initial: Any?,
        saved: Map<String, List<Any?>>? = null,
    ) : AutoCloseable {
        var session by mutableStateOf(initial)
        lateinit var open: MutableState<Boolean>
        lateinit var caller: Any
        var report: TvDiagnosticsExportState? = null
        lateinit var setReport: (TvDiagnosticsExportState) -> Unit
        private val registry = SaveableStateRegistry(saved) { true }
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent {
                CompositionLocalProvider(LocalSaveableStateRegistry provides registry) {
                    val authority = stampOf(session)
                    val visit = rememberDiagnosticsOpen(authority)
                    val retainedCaller = remember { Any() }
                    SideEffect { open = visit; caller = retainedCaller }
                    if (visit.value) {
                        key(authority) {
                            var state by rememberSaveable(stateSaver = TvDiagnosticsExportSaver) { mutableStateOf(TvDiagnosticsExportState()) }
                            SideEffect { report = state; setReport = { state = it } }
                        }
                    } else {
                        SideEffect { report = null }
                    }
                }
            }
            drain()
        }
        fun drain() = repeat(3) {
            scope.runCurrent(); Snapshot.sendApplyNotifications(); scope.runCurrent()
            clock.sendFrame(++frame * 16_666_667L); scope.runCurrent()
        }
        fun save(): Map<String, List<Any?>> = registry.performSave()
        override fun close() { composition.dispose(); recomposer.close(); scope.runCurrent() }
    }

    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
