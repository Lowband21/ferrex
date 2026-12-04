package com.ferrex.android.navigation

import android.app.Application
import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.contentaccess.ContentAccessState
import java.time.Instant
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The browse grids report their viewport on every scroll frame. The bridge carries discrete events
 * only, so a frame that moves an already recorded viewport must not re-encode the envelope through
 * Rust; the latest position is written when the system saves state and still survives process death.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PhoneShellScrollPersistenceTest {
    private val dispatcher = StandardTestDispatcher()
    private val owners = ViewModelStore()
    private val sessions = MutableStateFlow<SignedInSession?>(null)
    private val authorities = MutableStateFlow(ContentAccessState())
    private val grant = ContentAccessSnapshot("user", "server-id", 1, 1, listOf("library"),
        Instant.ofEpochMilli(0).toString(), Instant.ofEpochMilli(10000).toString())

    private fun owner(handle: SavedStateHandle) =
        PhoneShellViewModel(handle, sessions, authorities, { _, request -> PhoneRestoreRead(request.shell, emptyList()) }) { 1000L }.also { owners.put("owner", it) }

    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun close() { owners.clear(); Dispatchers.resetMain() }

    @Test fun theEnvelopeIsWrittenWhenTheSystemSavesStateNotPerChange() = runTest(dispatcher) {
        sessions.value = testSession("http://server", CurrentUser("user", "name"), loginGeneration = "login")
        authorities.value = ContentAccessState("http://server", "user", grant, 1)
        val saved = SavedStateHandle()
        val first = owner(saved); runCurrent()
        val written = saved.get<String>(PhoneShellRestoreEnvelope.KEY)
        val key = "library:Movies:library:Posters"
        first.recordViewport(PhoneViewport(key, "movie:0", 0, 0)) // A new viewport is a discrete change.
        for (frame in 1..30) first.recordViewport(PhoneViewport(key, "movie:${frame / 10}", frame / 10, frame * 9))
        val last = PhoneViewport(key, "movie:3", 3, 270)
        assertEquals(last, first.viewport(key))
        assertEquals("neither a discrete change nor a scroll frame encodes the envelope (S11)",
            written, saved.get<String>(PhoneShellRestoreEnvelope.KEY))

        val state = saved.savedStateProvider().saveState() // The system saves state before the process can die.
        owners.clear()
        val restored = owner(SavedStateHandle.createHandle(state, null)); runCurrent()
        assertEquals(last, restored.viewport(key))
    }

    /** Composition reads the envelope: a scroll frame must not invalidate those reads, a discrete change must. */
    @Test fun aScrollFrameDoesNotNotifyCompositionButADiscreteChangeDoes() = runTest(dispatcher) {
        sessions.value = testSession("http://server", CurrentUser("user", "name"), loginGeneration = "login")
        authorities.value = ContentAccessState("http://server", "user", grant, 1)
        val shell = owner(SavedStateHandle()); runCurrent()
        val key = "library:Movies:library:Posters"
        shell.recordViewport(PhoneViewport(key, "movie:0", 0, 0))
        Snapshot.sendApplyNotifications()
        val read = mutableSetOf<Any>()
        Snapshot.observe(readObserver = { read += it }) { shell.state; shell.hasPendingRestore; shell.viewport(key) }
        var notified = false
        val observer = Snapshot.registerApplyObserver { changed, _ -> if (changed.any { it in read }) notified = true }
        try {
            val frame = PhoneViewport(key, "movie:1", 1, 40)
            shell.recordViewport(frame); Snapshot.sendApplyNotifications()
            assertFalse("a scroll frame leaves composition alone", notified)
            assertEquals("the frame is still the recorded viewport", frame, shell.viewport(key))
            shell.selectLibrary("library", HomeLibraryTab.Movies); Snapshot.sendApplyNotifications()
            assertTrue("a discrete change notifies its readers", notified)
        } finally { observer.dispose() }
    }
}
