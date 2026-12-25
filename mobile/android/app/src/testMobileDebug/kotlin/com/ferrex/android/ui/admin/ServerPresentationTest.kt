package com.ferrex.android.ui.admin

import com.ferrex.android.core.admin.AdminPermissions
import com.ferrex.android.core.admin.ServerHealth
import com.ferrex.android.core.admin.ServerJobs
import com.ferrex.android.core.admin.ServerJson
import com.ferrex.android.core.admin.ServerLibraries
import com.ferrex.android.core.admin.ServerNeed
import com.ferrex.android.core.admin.ServerPlayback
import com.ferrex.android.core.admin.ServerSample
import com.ferrex.android.core.admin.consoleAddress
import java.time.Instant
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The expected words are those that the tests of ferrex-console expect. */
class ServerPresentationTest {
    private fun clock(now: Long, ahead: Int) =
        ServerClock(now, ZoneOffset.ofHours(ahead)) { DateTimeFormatter.ofPattern("HH:mm").format(it) }

    private val evening = clock(ServerSample.NOW, 1)

    @Test fun timesAreSaidTheShortestWayThatIsClear() {
        val clock = clock(Instant.parse("2026-12-24T23:30:00Z").toEpochMilli(), 2)
        for ((time, words) in listOf(
            "2026-12-24T23:05:00Z" to "01:05",
            "2026-12-24T17:42:00Z" to "yesterday 19:42",
            "2026-12-21T10:00:00Z" to "Monday 12:00",
            "2026-12-03T10:00:00Z" to "3 December",
            "2025-01-09T10:00:00Z" to "9 January 2025",
            "nonsense" to "nonsense",
        )) assertEquals(words, clock.say(time))
        assertEquals("1 hour", clock.lasting("2026-12-24T22:29:00Z"))
        assertEquals("59 seconds", clock.lasting("2026-12-24T23:29:01Z"))
    }

    @Test fun aNoticeDoesNotCallForAnyone() {
        fun said(vararg weights: String) = ServerHealth(needs = weights.map { ServerNeed(weight = it) }).summary()
        assertEquals("Everything is well.", said())
        assertEquals("Running.", said("notice"))
        assertEquals("Running. One thing needs you.", said("notice", "trouble"))
        assertEquals("Running. Two things need you.", said("attention", "trouble"))
        assertEquals("Running. 12 things need you.", said(*Array(12) { "attention" }))
    }

    @Test fun aNeedSaysSinceWhenAndWhatItMeans() {
        val health = ServerJson.decodeFromString<ServerHealth>(ServerSample.health)
        assertEquals("Running for 4 days · Version 0.208.0", health.about(evening))
        assertEquals("Since yesterday 04:00. The disk is full. The server tries again in an hour.", health.needs[1].said(evening))
    }

    @Test fun aStreamIsSaidInAFewWords() {
        val now = ServerJson.decodeFromString<ServerPlayback>(
            ServerSample.playback(ServerSample.anna, ServerSample.ben, ServerSample.clara))
        val anna = now.watching[0]
        assertEquals("3 people are watching", now.summary())
        assertEquals("One person is watching", ServerPlayback(listOf(anna, anna.copy(title = "Dark"))).summary())
        assertEquals("Anna · Living room", anna.who())
        assertEquals("1:12:30 of 1:57:00", anna.place())
        assertEquals(0.62f, anna.share()!!, 0.01f)
        assertNull("a length that nobody knows", anna.copy(duration = 0.0).share())
        assertEquals("Stop Arrival?", anna.stopQuestion())
        assertEquals("Anna sees that an administrator stopped it, and can start it again in a minute.", anna.stopConsequence())
    }

    @Test fun aScanSaysHowItGetsOn() {
        fun films(scan: String) = ServerJson.decodeFromString<ServerLibraries>(ServerSample.libraries(scan)).all[1]
        val running = films(ServerSample.scan("running"))
        assertEquals("Scanning, 312 of 1,204 folders", running.scan!!.status())
        assertEquals("Paddington 2 (2017)", running.looksAt())
        assertEquals("Paused at 312 of 1,204 folders", films(ServerSample.scan("paused")).scan!!.status())
        assertEquals("Looking for folders", running.scan!!.copy(total = 0).status())
    }

    @Test fun jobsAreSaidInALineEach() {
        val jobs = ServerJson.decodeFromString<ServerJobs>(ServerSample.jobs)
        assertEquals("the scan is there already", listOf("Getting details"), jobs.others(scans = true).map { it.title })
        assertEquals("6 running, 212 waiting", jobs.others(scans = true).single().numbers())
        assertEquals(2, jobs.others(scans = false).size)
        assertEquals("14 jobs failed", jobs.failures())
        assertEquals("Several titles fit the name equally well", jobs.failed.single().reason())
        val newer = ServerSample.jobs.replace("\"about\"", "\"why\":\"The artwork does not exist any more\",\"about\"")
        assertEquals("a newer server has the words itself", "The artwork does not exist any more",
            ServerJson.decodeFromString<ServerJobs>(newer).failed.single().reason())
        assertEquals("Getting details in Films · 14 times, last 18:12", jobs.failed.single().about(evening))
    }

    @Test fun onlyAnAddressThatABrowserUnderstandsIsOffered() {
        assertEquals("https://films.example/", consoleAddress("https://films.example/"))
        assertEquals("http://nas:3000/#settings", consoleAddress("http://nas:3000", "settings"))
        for (other in listOf("ferrex://server/abc", "ftp://films.example", "films.example", "https://", "https://no host", ""))
            assertNull(other, consoleAddress(other))
    }

    @Test fun onlyWhoeverMaySetAnAddressIsToldTo() {
        fun help(vararg rights: String) = AdminPermissions("self", permissions = rights.associateWith { true }).noWebAddress()
        assertEquals("This app reaches the server through a direct connection, which no browser can use. " +
            "Open the console on a computer in its network and set the server's web address under Network. Then it opens from " +
            "here too.",
            help("server:read_settings", "server:update_settings"))
        assertEquals("This app reaches the server through a direct connection, which no browser can use. " +
            "Open the console on a computer in its network.", help("server:read_settings"))
    }

    @Test fun aMissingConsoleIsSaidInWordsThatHoldBehindAProxyToo() = assertEquals(
        "The server shows no console at https://films.example, where settings, backups, people and logs would be. " +
            "It may need an update, or a proxy in front of it may let only the apps through.",
        noConsole("https://films.example/"))
}
