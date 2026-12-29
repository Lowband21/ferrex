package com.ferrex.android.ui.admin

import android.app.Application
import android.content.Intent
import androidx.compose.ui.semantics.SemanticsProperties
import com.ferrex.android.core.admin.SampleServer
import com.ferrex.android.core.admin.ServerSample
import com.ferrex.android.core.admin.ServerSample.answer
import com.ferrex.android.core.admin.ServerSample.playback
import com.ferrex.android.core.admin.directConnection
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.browse.PhoneShellDestination
import java.util.TimeZone
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.SocketPolicy
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/**
 * The account page and the Server screen as an administrator uses them, in the frame of the phone and
 * with a server that answers. With FERREX_CHANNEL_CAPTURE_DIR set, their pictures are kept there, one
 * for each screen that there is to scroll through.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "en-rGB-w411dp-h914dp-420dpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneServerScreenTest {
    private val zone = TimeZone.getDefault()
    @Before fun before() = TimeZone.setDefault(TimeZone.getTimeZone("GMT+1"))
    @After fun after() = TimeZone.setDefault(zone)

    private val administrator = "/users/self/permissions" to
        { answer("""{"user_id":"self","roles":[{"id":"role","name":"admin"}],"permissions":{"libraries:scan":true}}""") }

    private fun noConsole(server: SampleServer) =
        "The server shows no console at ${server.address}, where settings, backups, people and logs would be. " +
            "It may need an update, or a proxy in front of it may let only the apps through."

    private fun server(vararg more: Pair<String, () -> MockResponse>, direct: ServerConfig? = null) =
        SampleServer(administrator, *more, direct = direct)
    private fun troubled(direct: ServerConfig? = null) = server(
        "/admin/health" to { answer(ServerSample.health) },
        "/admin/playback" to { answer(playback(ServerSample.anna, ServerSample.ben, ServerSample.clara)) },
        "/admin/libraries" to { answer(ServerSample.libraries(ServerSample.scan("running"))) },
        "/admin/jobs" to { answer(ServerSample.jobs) },
        direct = direct,
    )

    @Test fun theSignLeadsToTheScreenAndSomebodyIsStoppedAfterAYes() = troubled().use { server ->
        server.answers["/admin/playback/stop"] = {
            server.answers["/admin/playback"] = { answer(playback(ServerSample.anna, ServerSample.clara)) }
            answer(playback(ServerSample.anna, ServerSample.clara))
        }
        PhoneScreen(server, PhoneShellDestination.Home).use { screen ->
            screen.until("Two things need you on the server")
            screen.capture("server-sign-home")
            screen.tap("Connection status, open Account")
            screen.tap("Server")
            screen.until("Running. Two things need you.")
            assertFalse(screen.displays("A folder of Series does not answer"))
            screen.until("Server issues (2)")
            val before = screen.button("account.refresh").boundsInRoot
            screen.tap("server.issues")
            screen.until("A folder of Series does not answer")
            screen.capture("server-issues", at = "Close")
            screen.tap("server.issues.close")
            assertEquals(before, screen.button("account.refresh").boundsInRoot)
            for (words in listOf("3 people are watching", "Anna · Living room",
                "The connection carries 18 Mb/s", "0:06:20 of 1:57:00", "Scanning, 312 of 1,204 folders", "Paddington 2 (2017)",
                "6 running, 212 waiting", "14 jobs failed", "Open the whole console")) screen.until(words)
            assertFalse("the scan is told by its library", screen.displays("Reading folders"))
            screen.capture("server-trouble")

            screen.tap("Stop Spirited Away for Ben")
            screen.until("Ben sees that an administrator stopped it, and can start it again in a minute.")
            screen.capture("server-stop", at = "Cancel")
            screen.tap("Cancel")
            assertEquals(0, server.count("/admin/playback/stop", "POST"))
            screen.tap("Stop Spirited Away for Ben")
            screen.tap("server.stop.yes")
            screen.until("2 people are watching")
            assertFalse(screen.displays("Spirited Away"))
            screen.until("Stopped")
            screen.capture("server-stopped", at = "Stopped")
            assertEquals(1, server.count("/admin/playback/stop", "POST"))
        }
    }

    @Test fun theSignIsOnTheMenuWhereAccountHasNoIcon() = troubled().use { server ->
        for ((size, name) in listOf(1f to "server-sign", 2f to "server-sign-largest")) {
            RuntimeEnvironment.setFontScale(size)
            PhoneScreen(server, PhoneShellDestination.Libraries).use { screen ->
                screen.until("Two things need you on the server")
                screen.capture("$name-menu")
                screen.tap("Open navigation")
                screen.until("Close navigation")
                screen.capture("$name-drawer")
                screen.tap("Account")
                screen.until("Two things need you")
                screen.capture("$name-account", at = "Two things need you")
            }
        }
    }

    @Test fun aCalmServerSaysSoAndLeadsToItsConsole() = server(
        "/admin/health" to { answer(ServerSample.well) },
        "/admin/playback" to { answer(playback()) },
        "/admin/libraries" to { answer(ServerSample.libraries()) },
        "/admin/jobs" to { answer(ServerSample.idle) },
    ).use { server ->
        for ((size, name) in listOf(1f to "server-calm", 1.5f to "server-calm-150")) {
            RuntimeEnvironment.setFontScale(size)
            PhoneScreen(server).use { screen ->
                screen.until("How it is, who is watching and what it does")
                screen.tap("Server")
                for (words in listOf("Everything is well.", "Nobody is watching", "Nothing to do")) screen.until(words)
                screen.capture(name)
                screen.tap("Open the whole console")
                val opened = screen.opened()
                assertEquals(Intent.ACTION_VIEW, opened?.action)
                assertEquals("${server.address}/", opened?.dataString)
            }
        }
    }

    @Test fun aScanPausesAndGoesOn() = troubled().use { server ->
        val pressed = CountDownLatch(1)
        server.answers["/admin/libraries/${ServerSample.id(20)}/scan"] = {
            pressed.await(25, TimeUnit.SECONDS)
            server.answers["/admin/libraries"] = { answer(ServerSample.libraries(ServerSample.scan("paused"))) }
            answer("null")
        }
        PhoneScreen(server).use { screen ->
            screen.tap("Server")
            screen.tap("Pause the scan of Films")
            for (words in listOf("Pause the scan of Films", "Stop the scan of Films"))
                assertTrue("$words waits for the answer", SemanticsProperties.Disabled in screen.button(words).config)
            screen.capture("server-pausing", at = "Stop the scan of Films")
            pressed.countDown()
            for (words in listOf("Paused at 312 of 1,204 folders", "Go on with the scan of Films")) screen.until(words)
            screen.capture("server-paused", at = "Go on with the scan of Films")
        }
    }

    @Test fun aServerThatStopsAnsweringIsShownAsItWas() = troubled().use { server ->
        PhoneScreen(server).use { screen ->
            screen.tap("Server")
            for (words in listOf("Running. Two things need you.", "3 people are watching", "Paddington 2 (2017)", "14 jobs failed"))
                screen.until(words)
            for (path in server.answers.keys) if (path.startsWith("/admin/")) server.answers[path] = {
                MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
            }
            screen.until("Server issues (3)", step = 1_000)
            screen.tap("server.issues")
            screen.until("The server does not answer since 19:58. This is how it was then.")
            screen.tap("server.issues.close")
            assertTrue(screen.displays("Spirited Away"))
            screen.capture("server-lost")
        }
        PhoneScreen(server).use { screen ->
            screen.tap("Server")
            screen.until("Server issues (1)")
            screen.tap("server.issues")
            screen.until("The server does not answer. This fills in as soon as it is back.")
            screen.capture("server-never-answered")
        }
    }

    @Test fun aDirectConnectionOpensTheConsoleWhereTheServerSays() = directConnection().use { direct ->
        troubled(direct).use { server ->
            val late = CountDownLatch(1)
            server.answers["/admin/health"] = { late.await(25, TimeUnit.SECONDS); answer(ServerSample.health) }
            val help = "Settings, backups, people and logs are in the server's console. This app reaches the server through a " +
                "direct connection, which no browser can use. Open the console on a computer in its network and set the server's " +
                "web address under Network. Then it opens from here too."
            PhoneScreen(server).use { screen ->
                screen.tap("Server")
                screen.until("3 people are watching")
                assertFalse("nobody knows yet whether it has one", screen.displays(help))
                late.countDown()
                screen.until(help)
                screen.tap("server.issues")
                screen.revealIssue("Check again")
                screen.revealIssue("The last backup could not be made")
                assertFalse(screen.displays("Open setting"))
                assertFalse(screen.displays("Open the whole console"))
                screen.capture("server-direct", at = "Close")
                screen.tap("server.issues.close")

                server.answers["/admin/health"] = { answer(ServerSample.healthAt(server.address)) }
                screen.until("Open the whole console", step = 1_000)
                screen.until("Settings, backups, people and logs are there. It opens in the browser at ${server.address}/")
                screen.capture("server-direct-address")
                screen.tap("server.issues")
                screen.revealIssue("Open setting")
                screen.tap("Open setting")
                assertEquals("${server.address}/#settings", screen.opened()?.dataString)
            }
        }
    }

    @Test fun anOlderServerSaysOnceWhatItCannotDo() = server(
        "/admin/playback" to { answer("""{"watching":[{"user":"Anna","device":"Living room","title":"Arrival",
            "position":4350.0,"duration":7020.0,"plays":"Original","converted":false}]}""") },
    ).use { server ->
        server.console = { MockResponse().setResponseCode(404) }
        PhoneScreen(server).use { screen ->
            screen.tap("Server")
            screen.until("One person is watching")
            screen.until(noConsole(server))
            screen.capture("server-older")
            assertEquals("for how it is, and for scans and jobs together", 2, screen.count("This server cannot do that yet"))
            assertFalse("nobody can be stopped there", screen.displays("Stop Arrival for Anna"))
        }
    }

    @Test fun nothingLeadsToAConsoleThatIsNotThere() = troubled().use { server ->
        server.console = { MockResponse().setResponseCode(404) }
        PhoneScreen(server).use { screen ->
            screen.tap("Server")
            screen.until(noConsole(server))
            screen.tap("server.issues")
            screen.revealIssue("Check again")
            screen.revealIssue("The last backup could not be made")
            assertFalse(screen.displays("Open setting"))
            assertFalse(screen.displays("Open the whole console"))
        }
    }

    @Test fun aRemedyThatOnlyTheConsoleHasOpensItsPage() = troubled().use { server ->
        PhoneScreen(server).use { screen ->
            screen.tap("Server")
            screen.until("Server issues (2)")
            screen.tap("server.issues")
            screen.revealIssue("Open setting")
            screen.tap("Open setting")
            assertEquals("${server.address}/#settings", screen.opened()?.dataString)
            assertNull("one press, one page", screen.opened())
        }
    }

    @Test fun nothingIsLostWithLargeText() = troubled().use { server ->
        for ((size, name) in listOf(1.5f to "server-trouble-150", 2f to "server-largest-text")) {
            RuntimeEnvironment.setFontScale(size)
            PhoneScreen(server).use { screen ->
                screen.tap("Server")
                screen.until("Running. Two things need you.")
                screen.tap("server.issues")
                for (words in listOf("Check again", "Open setting")) {
                    screen.revealIssue(words)
                    val button = screen.button(words)
                    assertTrue(button.positionInRoot.x >= 0f && button.positionInRoot.x + button.size.width <= screen.width)
                }
                screen.tap("server.issues.close")
                for (words in listOf("Stop Arrival for Anna", "Pause the scan of Films",
                    "Stop the scan of Films", "Try again", "Open the whole console")) {
                    val button = screen.button(words)
                    val (left, wide) = button.positionInRoot.x to button.size.width
                    assertTrue("$words begins at $left and is $wide wide", left >= 0f && left + wide <= screen.width)
                }
                screen.capture(name)
                assertEquals("no text is cut at $size", emptyList<String>(), screen.cut())
                screen.tap("Stop Spirited Away for Ben")
                screen.capture("$name-stop", at = "Cancel")
                assertEquals("no text of the question is cut at $size", emptyList<String>(), screen.cut())
                screen.tap("Cancel")
            }
        }
    }

    @Config(qualifiers = "en-rGB-w1280dp-h800dp-land-xhdpi")
    @Test fun aTabletKeepsTheWayThereBesideIt() = troubled().use { server ->
        PhoneScreen(server).use { screen ->
            screen.until("Overview")
            screen.tap("Server")
            screen.until("Running. Two things need you.")
            assertTrue(screen.displays("Overview"))
            screen.capture("server-tablet")
        }
    }
}
