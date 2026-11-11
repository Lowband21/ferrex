package com.ferrex.android.navigation

import android.app.Application
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.contentaccess.*
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.navigation.AndroidNavigation.Companion.itemKey
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.RestoreState
import com.ferrex.presentation.core.Surface
import com.ferrex.presentation.core.ViewportAnchor
import java.time.Instant
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * The phone shell owner hosting the shared navigation controller (D17), through its production
 * path: the stored stack is the controller's bytes (I5), a restored stack is admitted only after
 * the owner's reads answer ResolveRestore, and every late read is dropped inside Rust (I2).
 * Process death is the system saving state, the owner being cleared, and a new owner built from
 * that saved state (S8, S10).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
class PhoneShellRestoreTest {
    private val dispatcher = StandardTestDispatcher()
    private val owners = ViewModelStore()
    private val library = "00000000-0000-4000-8000-0000000000aa"
    private val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie-7", library, BrowseSourceSurface.Search)
    private val authenticated = testSession("http://server", CurrentUser("user", "name"), loginGeneration = "login")
    private val sessions = MutableStateFlow<SignedInSession?>(null)
    private val grant = ContentAccessSnapshot("user", "server-id", 1, 1, listOf(library),
        Instant.ofEpochMilli(0).toString(), Instant.ofEpochMilli(10000).toString())
    private val authorities = MutableStateFlow(ContentAccessState())
    private val left = ViewportAnchor("movie:movie-7", 42u, 18u)

    private fun owner(handle: SavedStateHandle, resolve: suspend (RouteRestoreBinding, PhoneRestoreRequest) -> PhoneRestoreRead? =
        { _, request -> PhoneRestoreRead(request.shell, emptyList()) }) =
        PhoneShellViewModel(handle, sessions, authorities, resolve) { 1000L }.also { owners.put("owner", it) }

    /** The production facade over [owner], as rememberPhoneRouteState builds it. */
    private fun routes(owner: PhoneShellViewModel) = PhoneRouteState({ owner.state!! }, { owner.change(it) }, owner.navigation,
        readPlayback = { null }, changePlayback = { _: PlaybackRouteContract? -> }, admits = owner::admits)

    /** The lifecycle's publication: access that changed within the login is a new epoch of the session. */
    private fun authorize(snapshot: ContentAccessSnapshot = grant, epoch: Long = 1) {
        sessions.value = if (epoch == 1L) authenticated
            else testSession("http://server", CurrentUser("user", "name"), epoch.toULong(), loginGeneration = "login")
        authorities.value = ContentAccessState("http://server", "user", snapshot, epoch)
    }

    /** Libraries, then a detail opened from a grid scrolled to [left]; the system then saves state. */
    private fun TestScope.leaveADetailOpen(): Pair<android.os.Bundle, Pair<ULong, ULong>> {
        authorize()
        val saved = SavedStateHandle()
        val first = owner(saved); runCurrent()
        val routes = routes(first)
        routes.selectDestination(PhoneShellDestination.Libraries)
        first.navigation.anchorOf = { left }
        assertTrue(routes.openDetail(detail))
        first.navigation.anchorOf = { null }
        val frames = first.navigation.view.top.id to first.navigation.view.below!!.id
        val state = saved.savedStateProvider().saveState()
        owners.clear() // The process dies.
        return state to frames
    }

    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun close() { owners.clear(); Dispatchers.resetMain() }

    @Test fun processDeathRestoresTheSameFramesRouteAndAnchorOnlyAfterTheReads() = runTest(dispatcher) {
        val (state, frames) = leaveADetailOpen()
        val release = CompletableDeferred<Unit>()
        val requests = mutableListOf<PhoneRestoreRequest>()
        val handle = SavedStateHandle.createHandle(state, null)
        val stored = handle.get<String>(PhoneShellViewModel.NAVIGATION_KEY)
        assertNotNull(stored)
        val second = owner(handle) { _, request -> requests += request; release.await(); PhoneRestoreRead(request.shell, emptyList()) }
        runCurrent()
        assertEquals(RestoreState.RESOLVING, second.navigation.restore)
        assertNull("the shell waits for the reads", second.state)
        assertEquals(listOf(detail.itemKey()), requests.single().items.map { it.first })
        assertEquals(detail, requests.single().items.single().second)
        assertEquals("nothing is stored while the stack waits", stored, handle.get<String>(PhoneShellViewModel.NAVIGATION_KEY))
        release.complete(Unit); runCurrent()
        assertEquals(RestoreState.IDLE, second.navigation.restore)
        assertTrue(second.isAdmitted())
        assertEquals(frames.first, second.navigation.view.top.id)
        assertEquals("the restored frame shows the same host route", detail, second.navigation.detailRoute)
        assertEquals(Surface.Root, second.navigation.view.below?.surface)
        assertEquals(NavDestination.LIBRARIES, second.navigation.view.below?.destination)
        second.navigation.back(BackSource.SYSTEM)
        assertEquals(frames.second, second.navigation.view.top.id)
        assertEquals("the grid returns where it was left", left, second.navigation.takeAnchor(frames.second))
    }

    @Test fun aStoredFrameKeepsItsRouteHoweverManyFramesOpenAndCloseAboveIt() = runTest(dispatcher) {
        authorize()
        val saved = SavedStateHandle()
        val first = owner(saved); runCurrent()
        val routes = routes(first)
        routes.selectDestination(PhoneShellDestination.Libraries)
        val season = MediaRouteArgs(BrowseMediaType.Season, "season-s", library, BrowseSourceSurface.Search)
        assertTrue(routes.openDetail(season))
        val frame = first.navigation.view.top.id
        repeat(16) { n ->
            assertTrue(routes.openDetail(MediaRouteArgs(BrowseMediaType.Episode, "episode-$n", library, BrowseSourceSurface.LibraryGrid)))
            first.navigation.back(BackSource.SYSTEM)
        }
        assertEquals(frame, first.navigation.view.top.id)
        val state = saved.savedStateProvider().saveState()
        owners.clear() // The process dies.
        val second = owner(SavedStateHandle.createHandle(state, null)); runCurrent()
        assertEquals(frame, second.navigation.view.top.id)
        assertEquals("the stored frame keeps the route it was opened with, not one derived from its item",
            season, second.navigation.detailRoute)
    }

    @Test fun aFailedReadKeepsHomeUsableAndTheStoredStackWaitsForRetry() = runTest(dispatcher) {
        val (state, frames) = leaveADetailOpen()
        var reads = 0
        val second = owner(SavedStateHandle.createHandle(state, null)) { _, request ->
            reads++; if (reads == 1) null else PhoneRestoreRead(request.shell, emptyList())
        }
        runCurrent()
        assertEquals(RestoreState.FAILED, second.navigation.restore)
        assertTrue("Home stays usable", second.isAdmitted())
        assertEquals(PhoneShellDestination.Home, second.navigation.destination)
        second.retryAdmission(); runCurrent()
        assertEquals(2, reads)
        assertEquals(frames.first, second.navigation.view.top.id)
        assertEquals(detail, second.navigation.detailRoute)
    }

    @Test fun aReadAnsweringAnOlderOperationIsDroppedInRust() = runTest(dispatcher) {
        val (state, frames) = leaveADetailOpen()
        val reads = mutableListOf<CompletableDeferred<Unit>>()
        val second = owner(SavedStateHandle.createHandle(state, null)) { _, request ->
            val gate = CompletableDeferred<Unit>().also { reads += it }
            withContext(NonCancellable) { gate.await() }
            PhoneRestoreRead(request.shell, emptyList())
        }
        runCurrent()
        authorize(epoch = 2) // A grant change while the first read is in flight reads again.
        runCurrent()
        assertEquals(2, reads.size)
        reads[0].complete(Unit); runCurrent()
        assertEquals("the older read admits nothing", RestoreState.RESOLVING, second.navigation.restore)
        assertNull(second.state)
        reads[1].complete(Unit); runCurrent()
        assertEquals(frames.first, second.navigation.view.top.id)
    }

    @Test fun anotherAccountStartsFreshWithoutReading() = runTest(dispatcher) {
        val (state, _) = leaveADetailOpen()
        var reads = 0
        sessions.value = testSession("http://server", CurrentUser("other", "name"), loginGeneration = "login")
        authorities.value = ContentAccessState("http://server", "other", grant.copy(accountId = "other"), 1)
        val second = owner(SavedStateHandle.createHandle(state, null)) { _, request -> reads++; PhoneRestoreRead(request.shell, emptyList()) }
        runCurrent()
        assertEquals(0, reads)
        assertTrue(second.isAdmitted())
        assertEquals(1u, second.navigation.view.depth)
        assertEquals("other", second.state?.identity?.accountId)
    }

    @Test fun anItemTheReadsNoLongerFindIsDroppedFromTheRestoredStack() = runTest(dispatcher) {
        val (state, frames) = leaveADetailOpen()
        val second = owner(SavedStateHandle.createHandle(state, null)) { _, request ->
            PhoneRestoreRead(request.shell, request.items.map { it.first })
        }
        runCurrent()
        assertNull(second.navigation.detailRoute)
        assertEquals(frames.second, second.navigation.view.top.id)
        assertEquals(PhoneShellDestination.Libraries, second.navigation.destination)
    }

    @Test fun aRevokedLibraryDropsItsFrameAndSigningOutClearsTheStoredStack() = runTest(dispatcher) {
        authorize()
        val saved = SavedStateHandle()
        val owner = owner(saved); runCurrent()
        val routes = routes(owner)
        routes.selectDestination(PhoneShellDestination.Libraries)
        assertTrue(routes.openDetail(detail))
        assertNotNull(saved.get<String>(PhoneShellViewModel.NAVIGATION_KEY))
        authorize(grant.copy(permittedLibraryIds = listOf("00000000-0000-4000-8000-0000000000bb")), epoch = 2)
        runCurrent()
        assertNull("a frame from a revoked library is dropped", routes.selectedDetailRoute)
        assertEquals(PhoneShellDestination.Libraries, routes.selectedDestination)
        sessions.value = null
        runCurrent()
        assertNull("signing out clears the stored stack", saved.get<String>(PhoneShellViewModel.NAVIGATION_KEY))
        assertEquals(PhoneShellDestination.Home, owner.navigation.destination)
    }

    @Test fun corruptStoredBytesStartFreshAndCannotBecomeAStack() = runTest(dispatcher) {
        authorize()
        val handle = SavedStateHandle(mapOf(PhoneShellViewModel.NAVIGATION_KEY to "not base64 ✗",
            PhoneShellRestoreEnvelope.KEY to "A".repeat(200_000)))
        var reads = 0
        val owner = owner(handle) { _, request -> reads++; PhoneRestoreRead(request.shell, emptyList()) }
        runCurrent()
        assertEquals(0, reads)
        assertTrue(owner.isAdmitted())
        assertEquals(1u, owner.navigation.view.depth)
        assertEquals(PhoneShellDestination.Home, owner.navigation.destination)
    }
}
