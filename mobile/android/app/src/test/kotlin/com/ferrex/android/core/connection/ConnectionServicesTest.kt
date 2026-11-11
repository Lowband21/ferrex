package com.ferrex.android.core.connection

import com.ferrex.android.core.auth.ConnectResult
import com.ferrex.android.core.auth.LoginResult
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.SignedOutReason
import java.io.File
import java.nio.file.Files
import kotlinx.coroutines.CompletableDeferred
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * What the connection lifecycle's session signals mean for the server-scoped services (D6), on the
 * app's wiring ([ConnectionTestHost]): `ServerChosen` replaces them (item 6), and `AuthorityChanged`
 * with another login drops a pending save for good (Phase 1 row S9).
 */
class ConnectionServicesTest {
    private val servers = mutableListOf<FakeServer>()
    private val hosts = mutableListOf<ConnectionTestHost>()
    private val roots = mutableListOf<File>()

    @After fun close() {
        hosts.forEach { it.close() }
        servers.forEach { it.server.shutdown() }
        roots.forEach { it.deleteRecursively() }
        ContentAccessAuthority.publish(null, null, null, 0)
        ContentAccessAuthority.onStale = null
    }

    private fun fake(libraryName: String = "Movies") = FakeServer(libraryName = libraryName).also { servers += it }
    private fun host(fake: FakeServer, cache: File? = null) = ConnectionTestHost(fake, signedIn = true, cache).also { hosts += it }

    /**
     * Item 6: after choosing server B, nothing read from server A renders or is used. A's resident
     * library state and its disk cache go with A's session; B's services read B; a late read under
     * A's scope is refused before it is sent, and A's token never reaches B.
     */
    @Test fun choosingAnotherServerReplacesItsServicesAndNothingReadFromTheFirstIsUsed() {
        val a = fake("A movies")
        val b = fake("B movies").apply { logins["viewer"] = ACCOUNT to "b-access" }
        val root = Files.createTempDirectory("c4b-services").toFile().also { roots += it }
        val host = host(a, root).startReady()
        val libraries = host.libraries!!
        val scopeA = ServerCacheScope.from(a.url, ACCOUNT)
        val loaded = host.run { libraries.refreshLibraries(scopeA, null, false, false) }
        assertEquals(listOf("A movies"), loaded.libraries.map { it.name })
        fun lists() = root.walk().count { it.isFile && it.name == "list.fb" }
        assertEquals("A's list is cached", 1, lists())

        assertEquals(ConnectResult.Success(b.url), host.run { host.connection.chooseServer(b.url) })
        host.settle("SignedOut on B") { (host.state as? ConnectionState.SignedOut)?.reason == SignedOutReason.CHANGED_SERVER }
        val switched = a.count()
        host.settle("A's data cleared") { libraries.state.value.libraries.isEmpty() && host.idle() }
        assertNull(libraries.state.value.scope)
        assertNull(ContentAccessAuthority.state.value.snapshot)
        assertEquals("A's cache went with its session", 0, lists())

        // Signing in to B binds B's services.
        assertTrue(host.run { host.auth.loginWithPassword("viewer", "pw") } is LoginResult.Success)
        host.settle("Ready on B") { host.ready && host.connection.session.value?.serverUrl == b.url }
        val reloaded = host.run { libraries.refreshLibraries(ServerCacheScope.from(b.url, ACCOUNT), null, false, false) }
        assertEquals(listOf("B movies"), reloaded.libraries.map { it.name })
        // A late read under A's scope is refused before it is sent.
        val late = host.run { libraries.refreshLibraries(scopeA, null, false, false) }
        assertTrue(late.libraries.isEmpty())
        assertEquals(listOf("B movies"), libraries.state.value.libraries.map { it.name })
        assertEquals("nothing reached A after the switch", switched, a.count())
        assertTrue("A's token never reached B", b.arrivals.none { it.bearer == "stored-access" })
    }

    /**
     * S9 on the lifecycle's path: a save is pending when the user signs out and another account
     * signs in. `AuthorityChanged` names another login, the pending save is dropped, its late
     * answer is not kept for restore, and nothing is written again under the new account.
     */
    @Test fun s9AnAccountSwitchMidSaveDropsThePendingSaveAndWritesNothingUnderTheNewLogin() {
        val fake = fake().apply { logins["other"] = OTHER_ACCOUNT to "other-access" }
        val host = host(fake).startReady()
        val first = host.connection.session.value!!
        host.saveServer.addGate = CompletableDeferred()
        host.save.open(host.target)
        host.settle("chooser") { host.save.state.value.layer != null && host.idle() }
        host.save.choose(host.save.state.value.layer!!.id, KEEP_COLLECTION)
        host.settle("add sent") { host.saveServer.adds.size == 1 && host.idle() }
        assertNotNull("the pending save is kept for restore", host.saveStore.bytes)

        host.connection.activate(ConnectionActionKind.SIGN_OUT)
        host.settle("signed out") { (host.state as? ConnectionState.SignedOut)?.reason == SignedOutReason.SIGNED_OUT && host.idle() }
        assertTrue(host.run { host.auth.loginWithPassword("other", "pw") } is LoginResult.Success)
        host.settle("Ready as the other account") { host.ready && host.connection.session.value?.user?.id == OTHER_ACCOUNT }
        val second = host.connection.session.value!!
        assertNotEquals(first.loginGeneration, second.loginGeneration)
        assertTrue(second.authority.epoch > first.authority.epoch)

        // The first account's add answers late.
        host.saveServer.addGate!!.complete(Unit)
        host.pump(300)
        assertNull(host.save.state.value.layer)
        assertTrue(host.save.state.value.save.recent.isEmpty())
        assertNull("a dropped write is not kept for restore", host.saveStore.bytes)
        assertEquals("never sent again under the other account", 1, host.saveServer.adds.size)
        assertEquals(ACCOUNT, host.saveServer.adds.single().first.userId)
    }
}
