package com.ferrex.android.ui.admin

import android.app.Application
import com.ferrex.android.core.admin.SampleServer
import com.ferrex.android.core.admin.ServerSample
import com.ferrex.android.core.admin.ServerSample.answer
import com.ferrex.android.core.admin.ServerSample.refusal
import java.util.Collections
import okhttp3.mockwebserver.MockResponse
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/**
 * What the account pages offer to Anna, who may do some things and not others. Ben has an ordinary
 * account, and Clara is an administrator. With FERREX_CHANNEL_CAPTURE_DIR set, pictures are kept there.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "en-rGB-w411dp-h914dp-420dpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class AccountOffersTest {
    private val films = "/libraries/${ServerSample.id(20)}"
    private val overAccounts = arrayOf("users:read", "users:create", "users:update", "users:delete", "users:manage_roles")
    private val overLibraries = arrayOf("libraries:create", "libraries:update", "libraries:delete", "libraries:scan")
    private val ordinary = listOf("libraries:read", "media:stream")

    private fun <T> list(all: Collection<T>, one: (T) -> String) = all.joinToString(",", "[", "]", transform = one)
    private fun role(name: String, rights: List<String>) =
        """{"id":"role-$name","name":"$name","permissions":${list(rights) { "\"$it\"" }}}"""
    private val roles = mapOf("user" to ordinary, "admin" to listOf("users:manage_roles"), "scan_helper" to listOf("libraries:scan"))
        .mapValues { (name, rights) -> role(name, rights) }
    private fun held(id: String, rights: List<String>, vararg names: String) = """{"user_id":"$id",
        "roles":${list(names.toList()) { roles.getValue(it) }},"permissions":{${rights.joinToString { "\"$it\":true" }}}}"""
    private fun account(id: String, name: String, vararg names: String) =
        """{"id":"$id","username":"${name.lowercase()}","display_name":"$name","roles":${list(names.toList()) { "\"$it\"" }}}"""

    /** Runs [test] on the account page of somebody who has these [rights] beside the ordinary ones. */
    private fun household(vararg rights: String, administrator: Boolean = false, test: SampleServer.(PhoneScreen) -> Unit) {
        val refused = Collections.synchronizedList(mutableListOf<String>())
        // Like the server, it wants one of these rights.
        fun part(path: String, vararg wants: String, data: String): Pair<String, () -> MockResponse> = path to {
            if (administrator || wants.isEmpty() || wants.any { it in rights }) answer(data)
            else refusal(403, "That is not for you").also { refused += path }
        }
        val own = if (administrator) arrayOf("user", "admin") else arrayOf("user")
        SampleServer(
            part("/users/self/permissions", data = held("self", ordinary + rights, *own)),
            part("/users?include_inactive=true&limit=1000&offset=0", "users:read", data = """{"total":3,"users":[
                ${account("self", "Anna", *own)},${account("ben", "Ben", "user")},${account("clara", "Clara", "user", "admin")}]}"""),
            part("/users/ben/permissions", "users:read", data = held("ben", ordinary, "user")),
            part("/users/clara/permissions", "users:read", data = held("clara", ordinary, "user", "admin")),
            part("/admin/users/ben/content-access", "users:read",
                data = """{"account_id":"ben","all_libraries":false,"library_ids":["${ServerSample.id(20)}"],"revision":3}"""),
            part("/admin/users/ben/sessions", "users:read", data = """[{"id":"1","user_id":"ben","device_name":"Pixel 9","last_active":1798225080}]"""),
            part("/roles", "users:manage_roles", data = """{"roles":${list(roles.values) { it }}}"""),
            part("/permissions", "users:manage_roles",
                data = list(listOf("users:read", "libraries:scan")) { """{"name":"$it","category":"${it.substringBefore(':')}"}""" }),
            part("/admin/security/password-policy", "server:read_settings", data = """{"admin_password_policy":{"min_length":12},
                "user_password_policy":{"min_length":8},"pin_policy":{"min_length":4},"device_trust_policy":{"trust_duration_days":30}}"""),
            part("/libraries", data = """[{"id":"${ServerSample.id(20)}","name":"Films","library_type":"Movies","paths":["/mnt/media/films"]}]"""),
        ).use { server ->
            // The sign and the Server page ask for these whoever it is, and leave out what is refused.
            server.answers += mapOf(
                part("/admin/health", "server:read_settings", "server:manage_tasks", data = ServerSample.health),
                part("/admin/playback", "server:read_settings", data = ServerSample.playback(ServerSample.anna)),
                part("/admin/libraries", *overLibraries, data = ServerSample.libraries(ServerSample.scan("running"))),
                part("/admin/jobs", "server:read_settings", "server:manage_tasks", data = ServerSample.jobs),
            )
            PhoneScreen(server).use { screen ->
                screen.rest()
                server.test(screen)
            }
            assertEquals("a page asks only for what it gets", emptyList<String>(),
                refused.filter { it !in listOf("/admin/health", "/admin/playback", "/admin/libraries", "/admin/jobs") })
        }
    }

    private fun PhoneScreen.visit(words: String) { tap(words); rest() }
    private fun PhoneScreen.back() = visit("account.back")
    /** Those of [words] that are there. */
    private fun PhoneScreen.offers(vararg words: String) = words.filter(::displays)
    private fun PhoneScreen.pages() = offers("Server", "Users", "Roles & permissions", "Security", "Libraries & scans")
    private fun PhoneScreen.actions() =
        offers("account.save", "Reset password", "Permission overrides", "Delete account")
    private val notTheirs = "You can see this, but not change it."

    @Test fun whoeverMayOnlySeeAccountsReadsThem() = household("users:read") { screen ->
        assertEquals(listOf("Users"), screen.pages())
        screen.visit("Users")
        assertFalse(screen.displays("Create user"))
        screen.visit("Ben")
        assertEquals(emptyList<String>(), screen.actions())
        assertTrue(screen.displays(notTheirs))
        assertTrue(screen.isOff("account.field.Display name") && screen.isOff("Account active"))
        screen.capture("offers-account-seen")
        screen.visit("Library access")
        assertTrue(screen.isOff("Films"))
        assertFalse(screen.displays("Save library access"))
        screen.back()
        screen.visit("Active sessions")
        assertTrue(screen.displays("Pixel 9"))
        assertFalse(screen.displays("Sign out session"))
    }

    @Test fun whoeverManagesAccountsIsNoAdministrator() = household(*overAccounts) { screen ->
        assertEquals(listOf("Users", "Roles & permissions"), screen.pages())
        screen.visit("Users")
        screen.visit("Ben")
        assertEquals("only an administrator sets a password", listOf("account.save", "Permission overrides", "Delete account"), screen.actions())
        assertEquals("nobody gives what they do not have", listOf("User"), screen.offers("User", "Admin", "Scan_helper"))
        assertFalse(screen.isOff("User") || screen.isOff("account.field.Display name"))
        screen.capture("offers-account-managed")
        screen.visit("Library access")
        assertTrue(screen.displays("Save library access"))
        screen.back()
        screen.visit("Active sessions")
        assertTrue(screen.displays("Sign out session"))
        screen.back()
        screen.visit("Permission overrides")
        screen.tap("Libraries scan")
        assertEquals(listOf("Deny"), screen.offers("Allow", "Deny"))
        screen.tap("Users read")
        assertEquals(listOf("Allow", "Deny"), screen.offers("Allow", "Deny"))
        screen.back()
        screen.back()

        screen.visit("Clara")
        assertEquals("an administrator is not theirs to change", emptyList<String>(), screen.actions())
        assertTrue(screen.displays("Only an administrator can change an administrator."))
        assertTrue(screen.isOff("Admin") && screen.isOff("account.field.Display name"))
        screen.capture("offers-administrator-seen")
        screen.back()

        screen.visit("Create user")
        assertEquals(listOf("User", "account.save"), screen.offers("User", "Admin", "Scan_helper", "account.save"))
        assertFalse(screen.isOff("account.field.Password"))
    }

    @Test fun administratorsDoEverythingButLockThemselvesOut() = household(administrator = true) { screen ->
        assertEquals(listOf("Server", "Users", "Roles & permissions", "Security", "Libraries & scans"), screen.pages())
        screen.visit("Users")
        screen.visit("Ben")
        assertEquals(listOf("account.save", "Reset password", "Permission overrides", "Delete account"), screen.actions())
        assertFalse(screen.isOff("Admin") || screen.isOff("Scan_helper"))
        screen.back()
        screen.visit("Clara")
        assertEquals("the server wants the role gone first", listOf("account.save", "Reset password"), screen.actions())
        assertTrue(screen.displays("To delete this account, take the administrator role away from it first."))
        assertFalse(screen.isOff("Admin"))
        screen.capture("offers-administrator-changed")
        screen.back()
        screen.visit("Anna")
        assertEquals(listOf("account.save", "Reset password"), screen.actions())
        assertTrue(screen.isOff("Admin") && screen.isOff("Account active"))
        assertFalse(screen.isOff("Scan_helper"))
    }

    @Test fun whoeverSeesTheSettingsStopsNobody() = household("server:read_settings") { screen ->
        assertEquals(listOf("Server", "Security"), screen.pages())
        screen.visit("Server")
        screen.until("Server issues (2)")
        screen.tap("server.issues")
        screen.revealIssue("Open setting")
        assertFalse(screen.displays("Check again"))
        screen.tap("server.issues.close")
        for (words in listOf("One person is watching", "14 jobs failed")) screen.until(words)
        assertEquals(emptyList<String>(), screen.offers("Stop Arrival for Anna", "Check again", "Try again"))
        screen.capture("offers-server-seen")
        screen.back()
        screen.visit("Security")
        assertTrue(screen.displays(notTheirs))
        assertTrue(screen.isOff("account.field.Minimum length"))
        assertFalse(screen.displays("Save security settings"))
    }

    @Test fun whoeverRunsTheJobsDoesNotSeeWhoWatches() = household("server:manage_tasks") { screen ->
        assertEquals(listOf("Server"), screen.pages())
        screen.visit("Server")
        screen.until("Server issues (2)")
        screen.tap("server.issues")
        screen.revealIssue("Check again")
        assertFalse(screen.displays("Open setting"))
        screen.tap("server.issues.close")
        for (words in listOf("Try again", "What else this account may do is there. " +
            "It opens in the browser at $address/")) screen.until(words)
        assertEquals("settings are not theirs", emptyList<String>(), screen.offers("Open setting", "Watching now"))
        screen.capture("offers-server-run")
    }

    @Test fun whoeverScansLibrariesChangesNone() = household("libraries:scan") { screen ->
        assertEquals(listOf("Server", "Libraries & scans"), screen.pages())
        assertTrue(screen.displays("Which scans are running"))
        screen.visit("Server")
        screen.until("Stop the scan of Films")
        assertEquals(emptyList<String>(), screen.offers("How it is", "Watching now"))
        screen.capture("offers-server-scans")
        screen.back()
        screen.visit("Libraries & scans")
        assertFalse(screen.displays("Add library"))
        screen.visit("Films")
        assertTrue(screen.displays(notTheirs))
        assertEquals(listOf("Scans"), screen.offers("Scans", "Browse server folders", "Remove library", "account.save"))
        assertTrue(screen.isOff("account.field.Library name"))
        screen.capture("offers-library-seen")
    }

    @Test fun aRefusalSaysWhy() = household("users:read", "users:update", "libraries:update") { screen ->
        val meanwhile = "Somebody took this right from you a moment ago"
        answers += mapOf("/users/ben" to { refusal(403, meanwhile) }, films to { refusal(403, meanwhile) })
        screen.visit("Users")
        screen.visit("Ben")
        screen.write("Display name", "Benjamin")
        screen.visit("account.save")
        assertEquals(1, count("/users/ben", "PUT"))
        assertTrue(screen.displays(meanwhile))
        screen.back()
        screen.back()
        screen.visit("Libraries & scans")
        screen.visit("Films")
        screen.write("Library name", "Cinema")
        screen.visit("account.save")
        assertEquals(1, count(films, "PUT"))
        assertTrue(screen.displays(meanwhile))
    }
}
