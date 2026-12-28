package com.ferrex.android.core.admin

import androidx.compose.runtime.snapshots.Snapshot
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.admin.ServerSample.answer
import com.ferrex.android.core.admin.ServerSample.playback
import com.ferrex.android.core.admin.ServerSample.refusal
import com.ferrex.android.ui.admin.orders
import com.ferrex.android.ui.admin.status
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.json.Json
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.SocketPolicy
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** The requests are real and answered on other threads. Only the time between them is made up. */
@OptIn(ExperimentalCoroutinesApi::class)
class ServerWatchTest {
    private val time = TestCoroutineScheduler()
    private val main = StandardTestDispatcher(time)
    private val scope = CoroutineScope(main + SupervisorJob())
    private val owners = ViewModelStore()
    private val everything = arrayOf(
        "/admin/health" to { answer(ServerSample.health) },
        "/admin/playback" to { answer(playback(ServerSample.anna, ServerSample.ben)) },
        "/admin/libraries" to { answer(ServerSample.libraries(ServerSample.scan("running"))) },
        "/admin/jobs" to { answer(ServerSample.jobs) },
    )

    @Before fun before() = Dispatchers.setMain(main)
    @After fun after() {
        scope.cancel()
        owners.clear()
        time.runCurrent()
        Dispatchers.resetMain()
    }

    private fun watch(server: SampleServer) =
        ServerWatch(server.transport(), server.identity) { ServerSample.NOW + time.currentTime }.also { owners.put("server", it) }

    /** Whoever waits for a state hears that it changed, which is the frame's part in the app. */
    private fun goOn() {
        time.runCurrent()
        Snapshot.sendApplyNotifications()
        time.runCurrent()
    }

    /** Waits for something, while [step] milliseconds go by at each look. */
    private fun until(what: String, step: Long = 0, condition: () -> Boolean) {
        val end = System.nanoTime() + TimeUnit.SECONDS.toNanos(20)
        while (true) {
            if (step > 0) time.advanceTimeBy(step)
            goOn()
            if (condition()) return
            check(System.nanoTime() < end) { "It never came to this: $what" }
            Thread.sleep(2)
        }
    }

    /** Long enough for a request that should not be there. */
    private fun settle() = repeat(30) { goOn(); Thread.sleep(2) }

    @Test fun whatOnlyANewerServerKnowsCostsNothingElse() {
        val health = ServerJson.decodeFromString<ServerHealth>("""{"version":null,"mood":"fine","needs":[
            {"key":"a","weight":"emergency","title":"A","remedy":{"do":"order_a_disk","size":"14 TB"},"since":"x"},
            {"key":"b","weight":"notice","title":"B","remedy":{"do":"look_again"},"seen_by":["Anna"]}]}""")
        assertEquals("a weight that nobody knows is no reason to stay quiet", listOf(true, false), health.needs.map { it.calls })
        assertEquals(listOf(null, ServerRemedy.LookAgain), health.needs.map { need -> need.remedy?.let { ServerRemedy.of(it) } })
        for ((remedy, page) in listOf(
            """{"do":"open_library","id":""}""" to ServerRemedy.Console("libraries", "Add a library", listOf("libraries:create")),
            """{"do":"open_library","id":"7"}""" to ServerRemedy.Console("libraries", "Open library", AdminRights.LIBRARIES),
            """{"do":"open_jobs"}""" to ServerRemedy.Console("jobs", "Open jobs", AdminRights.WORK),
            """{"do":"open_backups"}""" to ServerRemedy.Console("backups", "Open backups", AdminRights.WORK),
            """{"do":"open_review"}""" to ServerRemedy.Console("review", "Look at them", listOf("libraries:scan", "libraries:update")),
            """{"do":"open_connections","one":["program","7"]}""" to ServerRemedy.Console("connections", "Open connections", emptyList()),
        )) assertEquals(page, ServerRemedy.of(ServerJson.decodeFromString(remedy)))
        val library = ServerJson.decodeFromString<ServerLibraries>(ServerSample.libraries(ServerSample.scan("stopping"))).all[1]
        assertEquals("312 of 1,204 folders", library.scan!!.status())
        assertEquals("nobody knows what it can do", emptyList<ScanOrder>(), library.scan!!.orders())
    }

    @Test fun anAnswerThatNamesNoNeedsIsNoGoodNews() = SampleServer("/admin/health" to { answer("{}") }).use { server ->
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("an answer") { watch.health.trouble != null }
        assertEquals(ServerTrouble.NotUnderstood, watch.health.trouble)
        assertNull(watch.health.known)
    }

    @Test fun theScreenAsksAgainWhileItIsOpenAndNotAfterwards() = SampleServer(*everything).use { server ->
        val times = java.util.concurrent.ConcurrentHashMap<String, MutableList<Long>>()
        for ((path, answer) in everything) server.answers[path] = {
            times.getOrPut(path) { java.util.Collections.synchronizedList(mutableListOf()) } += time.currentTime
            answer()
        }
        val watch = watch(server)
        settle()
        assertEquals("nobody looks yet", 0, server.asked.size)
        val open = scope.launch { watch.follow() }
        until("the third look at how it is", step = 100) { server.count("/admin/health") == 3 }
        for ((path, asked) in times) {
            val pause = if (path == "/admin/health") 15_000 else 5_000
            assertTrue("$path at $asked", asked.zipWithNext().all { (before, after) -> after - before >= pause })
        }
        assertTrue(server.count("/admin/playback") > 3)
        open.cancel()
        until("the last answer") { open.isCompleted }
        val before = server.asked.size
        time.advanceTimeBy(10 * 60_000)
        settle()
        assertEquals(before, server.asked.size)
    }

    @Test fun anOlderServerIsAskedOnceForWhatItDoesNotHave() = SampleServer(
        "/admin/playback" to { answer("""{"watching":[{"user":"Anna","title":"Arrival","plays":"Original","converted":false}]}""") },
    ).use { server ->
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("everything is known") { watch.playback.known != null && listOf(watch.health, watch.jobs, watch.libraries).all { it.missing } }
        val anna = watch.playback.known!!.watching.single()
        watch.ask(anna)
        assertNull("this server cannot stop anybody", watch.question)
        until("the rest goes on", step = 100) { server.count("/admin/playback") == 4 }
        assertEquals(listOf(1, 1, 1), listOf("/admin/health", "/admin/jobs", "/admin/libraries").map { server.count(it) })
        assertNull("it answers", watch.loss)
        // Somebody updates the server and pulls.
        server.answers["/admin/health"] = { answer(ServerSample.well) }
        watch.refresh()
        until("the new answer") { watch.health.known != null && !watch.refreshing }
    }

    @Test fun aConsoleThatIsNotThereIsFoundOutWithoutTheSignIn() = SampleServer(*everything).use { server ->
        server.console = { MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST) }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("the first question") { server.visits().isNotEmpty() }
        settle()
        assertFalse("without an answer nobody knows", watch.hasNoConsole)
        server.console = { MockResponse().setResponseCode(404) }
        until("an answer half a minute later", step = 1_000) { watch.hasNoConsole }
        val asked = server.visits().size
        time.advanceTimeBy(120_000)
        settle()
        assertEquals("it is not asked again while the screen is open", asked, server.visits().size)
        // Somebody updates the server and pulls. It sends browsers on to another page.
        server.console = { MockResponse().setResponseCode(302).setHeader("Location", "${server.address}/elsewhere") }
        watch.refresh()
        until("there is something to open") { !watch.hasNoConsole }
        val visits = server.visits()
        assertEquals("nobody follows it", setOf("/"), visits.map { it.path }.toSet())
        assertTrue("a browser is not signed in either", visits.all { it.method == "HEAD" && it.getHeader("Authorization") == null })
    }

    @Test fun aDirectConnectionHasTheConsoleWhereTheServerSays() = directConnection().use { direct ->
        SampleServer(*everything, direct = direct).use { server ->
            val watch = watch(server)
            scope.launch { watch.follow() }
            until("an answer without an address") { watch.health.known != null }
            settle()
            assertNull(watch.console())
            assertEquals("there is nowhere to look", 0, server.visits().size)
            // Somebody sets it while the screen is open.
            server.console = { MockResponse().setResponseCode(404) }
            server.answers["/admin/health"] = { answer(ServerSample.healthAt(server.address)) }
            until("somebody looks there too", step = 1_000) { watch.hasNoConsole }
            assertEquals("${server.address}/#settings", watch.console("settings"))
            server.console = { MockResponse() }
            watch.refresh()
            until("there is something to open") { !watch.hasNoConsole }
            server.answers["/admin/health"] = { answer(ServerSample.healthAt("ftp://films.example.org")) }
            until("what is no web address does not count", step = 1_000) { watch.console() == null }
        }
    }

    @Test fun whoeverIsConnectedByAWebAddressKeepsIt() = SampleServer(*everything).use { server ->
        server.answers["/admin/health"] = { answer(ServerSample.healthAt("https://films.example.org")) }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("both answers") { watch.health.known != null && server.visits().size == 1 }
        assertEquals("https://films.example.org", watch.health.known!!.address)
        settle()
        assertEquals("${server.address}/#jobs", watch.console("jobs"))
        assertEquals("nobody looks elsewhere", 1, server.visits().size)
    }

    @Test fun whatAnAccountMayNotSeeIsNotAskedForAgain() = SampleServer(*everything).use { server ->
        server.answers["/admin/jobs"] = { refusal(403, "Admin access required") }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("the rest goes on", step = 100) { server.count("/admin/playback") == 4 }
        assertEquals("Admin access required", watch.jobs.denied)
        assertEquals(1, server.count("/admin/jobs"))
        assertNotNull(watch.libraries.known)
    }

    @Test fun someoneIsStoppedAfterAYesOnceAndWithTheKeyThatCame() = SampleServer(*everything).use { server ->
        // A newer server may need more to tell two streams apart.
        val key = ServerSample.key(2).dropLast(1) + ""","screen":2}"""
        server.answers["/admin/playback"] = { answer(playback(ServerSample.anna, ServerSample.ben.replace(ServerSample.key(2), key))) }
        val released = CountDownLatch(1)
        server.answers["/admin/playback/stop"] = {
            released.await(10, TimeUnit.SECONDS)
            server.answers["/admin/playback"] = { answer(playback(ServerSample.anna)) }
            answer(playback(ServerSample.anna))
        }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("two watch") { watch.playback.known?.watching?.size == 2 }
        val ben = watch.playback.known!!.watching[1]
        watch.yes()
        watch.ask(ben)
        watch.no()
        watch.yes()
        settle()
        assertEquals("nobody said yes to anything", 0, server.count("/admin/playback/stop", "POST"))

        watch.ask(ben)
        watch.yes()
        watch.yes()
        assertTrue("it is on its way", watch.isStopping(ben))
        watch.ask(ben)
        assertNull("which is not asked twice", watch.question)
        until("the server hears of it") { server.count("/admin/playback/stop", "POST") == 1 }
        assertTrue(watch.isStopping(ben))
        released.countDown()
        until("Ben is gone") { !watch.isStopping(ben) }
        assertEquals(listOf("Anna"), watch.playback.known!!.watching.map { it.user })
        assertEquals(ServerNotice("Stopped", wrong = false, number = 1), watch.notice)
        val sent = server.asked.single { it.method == "POST" }
        assertEquals(Json.parseToJsonElement(key), Json.parseToJsonElement(sent.body.readUtf8()))
    }

    @Test fun aRefusalIsToldInTheWordsOfTheServer() = SampleServer(*everything).use { server ->
        server.answers["/admin/playback/stop"] = { refusal(404, "Nobody is watching this any more") }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("two watch") { watch.playback.known?.watching?.size == 2 }
        val ben = watch.playback.known!!.watching[1]
        watch.ask(ben)
        watch.yes()
        until("the answer") { watch.notice != null }
        assertEquals("Nobody is watching this any more.", watch.notice!!.text)
        assertTrue(watch.notice!!.wrong)
        assertFalse(watch.isStopping(ben))
        assertNotNull("no older server, only a stream that is over", watch.playback.known)
    }

    @Test fun ordersAndSecondTriesNameWhatTheyAreAbout() = SampleServer(*everything).use { server ->
        val films = "/admin/libraries/${ServerSample.id(20)}/scan"
        server.answers[films] = { answer(ServerSample.libraries(ServerSample.scan("paused"))) }
        server.answers["/admin/jobs/try-again"] = { answer(ServerSample.idle) }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("all is known") { watch.libraries.known != null && watch.jobs.known != null }
        watch.order(watch.libraries.known!!.all[1], ScanOrder.Pause)
        watch.tryAgain(watch.jobs.known!!.failed.single())
        until("both arrive") { server.count(films, "POST") == 1 && server.count("/admin/jobs/try-again", "POST") == 1 }
        val sent = server.asked.filter { it.method == "POST" }.associate { it.path!!.removePrefix("/api/v1") to it.body.readUtf8() }
        assertEquals("""{"do":"pause"}""", sent[films])
        assertEquals(Json.parseToJsonElement(ServerSample.which), Json.parseToJsonElement(sent["/admin/jobs/try-again"]!!))
    }

    @Test fun lookingAgainSaysSoIfNothingChanged() = SampleServer(*everything).use { server ->
        server.answers["/admin/health/look"] = { answer(ServerSample.health) }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("two things") { watch.calls == 2 }
        val folder = watch.health.known!!.needs.first()
        watch.lookAgain(folder)
        until("the answer") { !watch.isLooking() }
        assertEquals("It is still the same", watch.notice?.text)
        server.answers["/admin/health"] = { answer(ServerSample.well) }
        watch.heard(watch.notice!!)
        watch.lookAgain(folder)
        until("the better answer") { !watch.isLooking() }
        assertNull("everybody can see that it is gone", watch.notice)
        assertEquals(0, watch.calls)
    }

    @Test fun theSignIsSeldomAskedFor() = SampleServer("/admin/health" to { answer(ServerSample.health) }).use { server ->
        val watch = watch(server)
        var front = scope.launch { watch.glance() }
        until("the count") { watch.calls == 2 }
        time.advanceTimeBy(4 * 60_000)
        settle()
        assertEquals("not yet", 1, server.count("/admin/health"))
        until("a few minutes later", step = 1_000) { server.count("/admin/health") == 2 }
        settle()
        // Whoever only answers a message is back at once.
        front.cancel()
        front = scope.launch { watch.glance() }
        settle()
        assertEquals(2, server.count("/admin/health"))
        front.cancel()
        time.advanceTimeBy(60_000)
        server.answers["/admin/health"] = { answer(ServerSample.health.replace("\"attention\"", "\"notice\"")) }
        scope.launch { watch.glance() }
        until("notices do not call for anybody") { server.count("/admin/health") == 3 && watch.calls == 0 }
    }

    @Test fun whoeverIsNoAdministratorIsAskedAboutOnce() = SampleServer(
        "/admin/health" to { refusal(403, "Admin access required") },
    ).use { server ->
        val watch = watch(server)
        repeat(3) {
            val front = scope.launch { watch.glance() }
            until("there is nothing to wait for") { front.isCompleted }
            time.advanceTimeBy(60 * 60_000)
        }
        assertEquals(1, server.count("/admin/health"))
        assertEquals(0, watch.calls)
    }

    @Test fun aServerThatIsGoneIsMissedAfterTheSecondTimeAndWhatWasKnownStays() = SampleServer(*everything).use { server ->
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("all is known") { listOf(watch.health, watch.playback, watch.libraries, watch.jobs).all { it.known != null } }
        val lost = AtomicInteger()
        server.answers["/admin/playback"] = {
            if (lost.getAndIncrement() == 0) MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
            else answer(playback(ServerSample.anna))
        }
        until("the answer after the lost one", step = 100) {
            assertNull("one lost answer is not worth telling", watch.loss)
            watch.playback.known!!.watching.size == 1
        }
        for (path in server.answers.keys) server.answers[path] = {
            MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST)
        }
        until("it is missed", step = 100) { watch.loss != null }
        assertTrue(watch.loss!!.since!! in ServerSample.NOW until ServerSample.NOW + time.currentTime)
        assertEquals("Anna", watch.playback.known!!.watching.single().user)
        for ((path, answer) in everything) server.answers[path] = answer
        until("it is back", step = 100) { watch.loss == null }
    }

    @Test fun anAnswerThatWasOvertakenDoesNotCount() = SampleServer(*everything).use { server ->
        val (asked, late) = AtomicInteger() to CountDownLatch(1)
        server.answers["/admin/playback"] = {
            if (asked.getAndIncrement() > 0) answer(playback(ServerSample.anna)) else {
                late.await(10, TimeUnit.SECONDS)
                answer(playback(ServerSample.anna, ServerSample.ben))
            }
        }
        val watch = watch(server)
        scope.launch { watch.follow() }
        until("the first question") { asked.get() == 1 }
        watch.refresh()
        until("the answer to the second") { watch.playback.known?.watching?.size == 1 }
        late.countDown()
        settle()
        assertEquals("Ben stopped in between", 1, watch.playback.known!!.watching.size)
    }
}
