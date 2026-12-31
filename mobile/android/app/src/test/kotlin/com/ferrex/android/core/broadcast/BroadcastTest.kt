package com.ferrex.android.core.broadcast

import com.ferrex.android.core.channels.ChannelCredentials
import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.ui.broadcast.BroadcastTab
import com.ferrex.android.ui.broadcast.Browser
import com.ferrex.android.ui.broadcast.GuideCursor
import com.ferrex.android.ui.broadcast.Playing
import com.ferrex.android.ui.broadcast.clock
import com.ferrex.android.ui.broadcast.otherOccurrence
import java.util.UUID
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.Request
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class BroadcastTest {
    private fun id() = UUID.randomUUID().toString()

    @Test
    fun lookingForOtherShowingsStartsAFreshWeekAndRespectsHiddenStations() {
        val last = GuideQuery("old", favourites = true, start = 1_800_000_000, offset = 32)
        assertEquals(GuideQuery(query = "Coast"), last.showings("  Coast "))
        val title = "🌊".repeat(175)
        assertEquals(
            GuideQuery(query = "🌊".repeat(160), hidden = true),
            last.copy(hidden = true).showings(title),
        )
    }

    @Test
    fun refreshedGuideKeepsTheViewersTimeAcrossALongShowOrGap() {
        val cursor = GuideCursor()
        fun cell(start: Long, end: Long) = GuideSlot(start, end, emptyList())
        assertEquals(1900L, cursor.enter(cell(1900, 3000), 1100))
        assertEquals(1900L, cursor.enter(cell(0, 7000), 1100))
        assertEquals(1900L, cursor.enter(cell(0, 7200), 1120))
        assertEquals(1900L, cursor.enter(cell(1800, 2400), 1120))
        assertEquals(2400L, cursor.enter(cell(2400, 3600), 1120))
    }

    @Test
    fun channelKeysPreviewThenOpenOnlyTheLastSelection() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            val session =
                BroadcastTransport(this, { ChannelCredentials("test") { true } }, { true })
                    .session(channelBinding(server.url("/").toString()))
            val browser = Browser(session, this, BroadcastTab.Guide)
            val stations =
                listOf("City", "Forest", "Coast", "Stadium").mapIndexed { index, name ->
                    Station(
                        id(),
                        "a",
                        name,
                        index.toString(),
                        favourite = false,
                        hidden = false,
                        programmes = emptyList(),
                    )
                }
            browser.guide = BroadcastGuide(1, 10, 0, 7200, stations.size, emptyList(), stations)
            browser.playing =
                Playing(
                    Tune(channel = stations.first().id),
                    "City",
                    ScreenTicket(id(), "", false, 1800),
                )
            val ticket = id()
            val url = "/api/v1/live/screens/" + ticket + "/index.m3u8?key=" + id()
            server.enqueue(
                MockResponse()
                    .setBody(
                        """{"data":{"id":"$ticket","manifest":"$url","start_at_beginning":false,"window_seconds":1800}}"""
                    )
            )
            browser.switch(-1)
            assertTrue(browser.tuning!!.contains("Stadium"))
            browser.switch(-1)
            assertTrue(browser.tuning!!.contains("Coast"))
            assertEquals(0, server.requestCount)
            kotlinx.coroutines.withTimeout(6000) {
                while (browser.tuning != null || browser.busy) kotlinx.coroutines.delay(20)
            }
            assertNull(browser.error)
            assertEquals(stations[2].id, browser.playing!!.target.channel)
            assertEquals(1, server.requestCount)
            assertTrue(server.takeRequest().body.readUtf8().contains(stations[2].id))
            browser.switch(1)
            browser.stop()
            kotlinx.coroutines.delay(340)
            assertEquals(1, server.requestCount)
            assertNull(browser.tuning)
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun channelSteppingKeepsFiltersAndWrapsAtTheLastStation() {
        val q = GuideQuery("coast", favourites = true, start = 1_800_000_000)
        val last = q.copy(offset = 64)
        assertEquals(last to 0, q.adjacent(0, -1, 65))
        assertEquals(q to 0, last.adjacent(0, 1, 65))
        assertEquals(q.copy(offset = 32) to 31, last.adjacent(0, -1, 65))
        assertNull(q.adjacent(-1, 1, 65))
        assertNull(q.adjacent(0, 1, 1))
        assertNull(last.adjacent(0, 1, 32))
    }

    @Test
    fun changingTheTimerDayKeepsTheLocalTimeAcrossBothClockChanges() {
        val clock = java.time.LocalTime.of(19, 30)
        for ((day, hours) in listOf("2026-03-28" to 23, "2026-10-24" to 25)) {
            val date = java.time.LocalDate.parse(day)
            val draft =
                RecordingDraft(id(), id(), "News", "timer", false, zone = "Europe/London")
                    .startOn(date)
                    .startAt(clock)
            val next = draft.startOn(date.plusDays(1))
            assertEquals(clock, next.localStart.toLocalTime())
            assertEquals(hours * 3600L, next.start - draft.start)
            val guide =
                BroadcastGuide(
                    1,
                    draft.start,
                    draft.start,
                    draft.start + 604800,
                    0,
                    emptyList(),
                    emptyList(),
                )
            assertEquals(next.start, guide.shifted(86400, draft.localStart.zone))
            assertEquals(guide.end, guide.shifted(14400))
            assertEquals(draft, next.startOn(date))
            assertEquals(draft.request, next.request)
        }
    }

    @Test
    fun endClockUsesTheNextDayAndElapsedMinutesAcrossTheClockChange() {
        val timer =
            RecordingDraft(id(), id(), "News", "timer", false, zone = "Europe/London")
                .startOn(java.time.LocalDate.parse("2026-03-28"))
                .startAt(java.time.LocalTime.of(23, 50))
        fun at(hour: Int, minute: Int) = timer.endingAt(java.time.LocalTime.of(hour, minute))
        assertEquals(15, at(0, 5)?.minutes)
        assertNull(at(1, 15))
        assertEquals(85, at(2, 15)?.minutes)
        assertNull(at(23, 50))
        assertEquals(timer.request, at(0, 5)?.request)
        val autumn = timer.startOn(java.time.LocalDate.parse("2026-10-24"))
        assertEquals(205, autumn.endingAt(java.time.LocalTime.of(2, 15))?.minutes)
    }

    @Test
    fun alignedIntervalsKeepBothRepeatedHoursAndCoverEveryGap() {
        val zone = java.time.ZoneId.of("Europe/London")
        fun anchor(isotime: String): Long {
            val now = java.time.Instant.parse(isotime).epochSecond
            return BroadcastGuide(1, now, now - 1800, now + 10800, 0, emptyList(), emptyList())
                .anchor(false, zone)
        }
        val first = anchor("2026-10-25T00:47:32Z")
        val second = anchor("2026-10-25T01:47:32Z")
        assertEquals(java.time.Instant.parse("2026-10-25T00:30:00Z").epochSecond, first)
        assertEquals(3600L, second - first)
        assertEquals(second, otherOccurrence(first, zone))
        assertEquals(first, otherOccurrence(second, zone))
        assertNull(otherOccurrence(second + 3600L, zone))
        assertNotEquals(clock(first, "HH:mm", zone), clock(second, "HH:mm", zone))
        val draft =
            RecordingDraft(id(), id(), "News", "timer", false, start = first, zone = zone.id)
        assertEquals(60, draft.endingAt(java.time.LocalTime.of(1, 30))?.minutes)
        assertEquals(45, draft.endingAt(java.time.LocalTime.of(1, 15))?.minutes)
        assertEquals(90, draft.endingAtSecond(second + 1800L)?.minutes)
        fun listing(from: Long, to: Long) =
            Airing(id(), "News", start = from, end = to, genre = "news")
        val station =
            Station(
                id(),
                id(),
                "City News",
                "7",
                favourite = false,
                hidden = false,
                programmes =
                    listOf(
                        listing(-60, 60),
                        listing(60, 305),
                        listing(450, 3600),
                        listing(4100, 9999),
                    ),
            )
        val cells = station.slots(0)
        assertEquals(2, cells.first().programmes.size)
        assertEquals(listOf(305L, 145L, 3150L, 500L, 3100L), cells.map { it.span })
        assertEquals(GuideQuery.WINDOW, cells.sumOf { it.span })
        assertTrue(cells.single { it.contains(305) }.programmes.isEmpty())
        assertNull(station.nowAt(305))
        assertEquals(8, station.gapMinutes(3600))
        assertEquals(60, station.gapMinutes(10020))
        assertEquals(station.programmes[2], station.nextAfter(305))
        assertEquals(station.programmes[2], station.nowAt(450))
        assertEquals(
            GuideQuery.WINDOW,
            station.copy(programmes = emptyList()).slots(0).single().span,
        )
    }

    @Test
    fun onAirMetadataFollowsTheBufferAcrossAChangeAndAMissingListing() {
        val news = AirTime(100, 135, "News")
        val film = AirTime(140, 180, "Film")
        val next = AirTime(180, 240, "Weather", end_inferred = true)
        val air = OnAir(id(), "Live", "6", 192, true, false, listOf(news, film, next))
        val r = Signal(false, duration_ms = 80000, first_ms = 110000, air = air)
        assertEquals(news, air.playing(requireNotNull(r.playhead(134999, 0, 0))))
        assertNull(air.playing(requireNotNull(r.playhead(null, 55, 0))))
        assertEquals(film, air.following(136))
        assertEquals(next, air.playing(requireNotNull(r.playhead(null, 15, 5000))))
        assertEquals(
            film,
            air.playing(requireNotNull(r.copy(ended = true).playhead(null, 15, 5000))),
        )
        assertNull(r.copy(air = null).playhead(null, 0, 0))
        val live = RecordingDraft("", air.channel, air.station, "now", false, expectedAiring = next)
        val sent = live.command()
        assertEquals(
            next,
            Json.decodeFromJsonElement(AirTime.serializer(), sent.getValue("expected_airing")),
        )
        assertTrue(
            sent
                .getValue("expected_airing")
                .jsonObject
                .getValue("end_inferred")
                .jsonPrimitive
                .boolean
        )
        assertFalse("seconds" in sent.getValue("schedule").jsonObject)
        assertEquals(sent, live.command())
        val selected = next.copy(season = 2, episode = 6)
        assertEquals("Weather · S2 E6", selected.label)
        for (kind in listOf("programme", "series")) {
            val plan = live.copy(kind = kind, programme = id(), expectedAiring = selected).command()
            assertEquals(
                selected,
                Json.decodeFromJsonElement(AirTime.serializer(), plan.getValue("expected_airing")),
            )
        }
        val missing = live.copy(expectedAiring = null).command()
        assertFalse("expected_airing" in missing)
        assertEquals(
            3600,
            missing.getValue("schedule").jsonObject.getValue("seconds").jsonPrimitive.int,
        )
        val legacy = live.copy(expectedAiring = null, programme = id()).command()
        assertFalse("expected_airing" in legacy)
        assertFalse("seconds" in legacy.getValue("schedule").jsonObject)
    }

    @Test
    fun timerUsesLocalWeekdaysAndStableRetryIdentity() {
        val draft =
            RecordingDraft(
                id(),
                id(),
                "News",
                "timer",
                false,
                start = 1_800_000_000,
                weekdays = setOf(5, 1, 3),
                minutes = 30,
                zone = "Europe/London",
                options = RecordingOptions(before = 60, after = 180, keep_latest = 3),
            )
        val command = draft.command()
        assertEquals(command, draft.command())
        assertEquals(draft.request, command.getValue("request").jsonPrimitive.content)
        assertEquals(
            "[1,3,5]",
            command.getValue("schedule").jsonObject.getValue("weekdays").toString(),
        )
        assertEquals(
            1_800_001_800,
            command.getValue("schedule").jsonObject.getValue("end").jsonPrimitive.int,
        )
        val series =
            draft
                .copy(weekdays = emptySet(), options = RecordingOptions(destination = id()))
                .repeatOn(setOf(2, 3))
        assertTrue(series.episode)
        assertNull(series.options.destination)
        assertFalse(series.repeatOn(emptySet()).episode)
        assertEquals(
            3,
            command.getValue("options").jsonObject.getValue("keep_latest").jsonPrimitive.int,
        )
    }

    @Test
    fun seriesFilterCanBeClearedWithoutCreatingAnotherRule() {
        val rule = id()
        val draft =
            RecordingDraft(id(), id(), "Series", "series", true, rule = rule, newOnly = true)
        val command = draft.copy(newOnly = false).command()
        assertEquals(rule, command.getValue("rule").jsonPrimitive.content)
        assertEquals("revise", command.getValue("op").jsonPrimitive.content)
        assertFalse(command.getValue("new_only").jsonPrimitive.boolean)
        assertFalse(command.containsKey("schedule"))
    }

    @Test
    fun jumpUsesTheCurrentEdgeEvenWhenAnEventDefaultsToTheBeginning() {
        for (growing in listOf(false, true)) {
            val screen = ScreenTicket(id(), "", growing, 1_800)
            assertNull(screen.livePosition(-1))
            assertEquals(0L, screen.livePosition(850))
            assertEquals(28_500L, screen.livePosition(30_000))
            assertEquals(68_500L, screen.livePosition(70_000))
        }
    }

    @Test
    fun decoderTicketIsStrictlyLocalAndRedacted() {
        val key = id()
        val screen = id()
        val path = "/api/v1/live/screens/" + screen + "/index.m3u8?key=" + key
        val t = ScreenTicket(screen, path, false, 1800)
        validateTicket(t)
        assertFalse(t.toString().contains(key))
        for (url in
            listOf(
                "https://other.invalid" + path,
                path + "&copy=1",
                path.replace(screen, id()),
                path.replace("index", "../index"),
            )) {
            assertTrue(
                runCatching { validateTicket(ScreenTicket(screen, url, false, 1800)) }.isFailure
            )
        }
    }

    @Test
    fun recordingAndGuideMatchTheServerAndTheFilingRequestUsesTheSameId() = runBlocking {
        val fixture =
            requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader()
                .use { Json.parseToJsonElement(it.readText()).jsonObject }
        val server = MockWebServer()
        server.start()
        try {
            val session =
                BroadcastTransport(this, { ChannelCredentials("test") { true } }, { true })
                    .session(channelBinding(server.url("/").toString()))
            for (section in listOf("guide", "recorder", "recordings_only", "household")) {
                server.enqueue(
                    MockResponse()
                        .setBody(
                            buildJsonObject {
                                    put("data", fixture.getValue(section))
                                }
                                .toString()
                        )
                )
            }
            val guide = session.guide(GuideQuery())
            assertNull(guide.sources.single().streams)
            assertEquals(1, guide.sources.single().in_use)
            val station = guide.channels.single()
            val schedule = session.schedule()
            val archived = session.guide(GuideQuery())
            assertTrue(archived.sources.isEmpty() && archived.hasRecorder && archived.read_only)
            assertFalse(archived.copy(recordings_available = false).hasRecorder)
            assertTrue(schedule.rules.single().newOnly)
            assertEquals(station.programmes.first(), schedule.recordings.first().programme)
            assertNull(station.programmes.last().new)
            val current = schedule.recordings.first()
            val overlap =
                current.copy(
                    id = id(),
                    programme = current.programme.copy(id = id()),
                    start = current.start + 1,
                )
            val both = schedule.copy(recordings = listOf(current, overlap))
            assertEquals(current, both.recordingOn(station.id, current.programme.id))
            assertEquals(overlap, both.recordingOn(station.id, null))
            assertNull(both.recordingOn(id(), null))
            assertNull(
                both
                    .copy(recordings = listOf(current.copy(shared = true)))
                    .recordingOn(station.id, null)
            )
            val source = guide.sources.single()
            assertEquals("1 in use", source.usage(false))
            assertEquals("Unavailable", source.copy(streams = 0).usage(false))
            assertEquals("Loading…", source.copy(streams = 0).usage(true))
            val saved = schedule.recordings.last()
            val household = session.schedule()
            assertTrue(household.rules.isEmpty())
            val edition = household.recordings.single()
            assertFalse(saved.shared)
            assertTrue(edition.shared && !edition.protected)
            val tile = schedule.watchCards().single { it.lead.id == saved.id }
            assertEquals(saved, tile.lead)
            assertEquals(734000L, tile.progress?.position_ms)
            assertEquals(true, tile.progress?.resume)
            assertNull(household.watchCards().single().progress)
            val sibling = saved.copy(id = id())
            val active = saved.copy(id = id(), status = "recording", media = null)
            val group = schedule.shelf.single()
            val many =
                schedule.copy(
                    recordings =
                        listOf(saved, sibling, active, saved.copy(id = id(), status = "deleted")),
                    shelf =
                        listOf(
                            group.copy(
                                editions = group.editions + WatchEdition(sibling.id, 0, true, false)
                            )
                        ),
                )
            assertEquals(listOf(active, saved), many.watchCards().map { it.lead })
            assertEquals(2, many.watchCards().last().count)
            assertTrue(many.watchCards("news").isEmpty())
            assertEquals(saved.media, edition.media)
            assertEquals(4_394_000_000L, saved.bytes)
            assertEquals(saved.id, saved.media?.item)
            assertNotNull(saved.media?.series)
            assertEquals(
                fixture.getValue("retain"),
                saved.action("retain", schedule.destinations.single().id),
            )
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun choosingOneAiringSendsExactlyTheTwoBookingsReviewed() {
        val fixture =
            requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader()
                .use { Json.parseToJsonElement(it.readText()).jsonObject }
        val codec = Json { ignoreUnknownKeys = true }
        val schedule =
            codec.decodeFromJsonElement(
                BroadcastSchedule.serializer(),
                fixture.getValue("competition"),
            )
        val job = schedule.recordings.first()
        val (choice, other) = schedule.alternatives(job).single()
        assertEquals(fixture.getValue("record_instead"), choice.command())
        assertEquals("Northern Coast", other.programme.title)
        assertTrue(schedule.copy(read_only = true).alternatives(job).isEmpty())
        assertTrue(
            schedule
                .copy(recordings = listOf(job, other.copy(protected = true)))
                .alternatives(job)
                .isEmpty()
        )
        assertTrue(schedule.alternatives(job.copy(start = job.start + 1)).isEmpty())
    }

    @Test
    fun aGrowingPlayerCanCarryItsPositionToTheFinishedRecording() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            val session =
                BroadcastTransport(this, { ChannelCredentials("watcher") { true } }, { true })
                    .session(channelBinding(server.url("/").toString()))
            val screen = id()
            val route = "/api/v1/live/screens/" + screen
            fun ticket(growing: Boolean) =
                ScreenTicket(screen, route + "/index.m3u8?key=" + id(), growing, 1800)
            repeat(2) {
                server.enqueue(
                    MockResponse().setBody("""{"data":{"ended":false,"duration_ms":45000}}""")
                )
            }
            session.renew(ticket(false), 32000L)
            assertEquals(route, server.takeRequest().path)
            val growing = ticket(true)
            session.renew(growing, 32000L)
            assertEquals(route + "?position_ms=32000", server.takeRequest().path)
            server.enqueue(MockResponse().setResponseCode(204))
            session.close(growing, 36412L)
            val last =
                kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                    requireNotNull(server.takeRequest(5, java.util.concurrent.TimeUnit.SECONDS))
                }
            assertEquals("DELETE", last.method)
            assertEquals(route + "?position_ms=36412", last.path)
            for (code in listOf(404, 410)) {
                server.enqueue(MockResponse().setResponseCode(code).setBody("Expired"))
                val expired =
                    runCatching { session.renew(ticket(false)) }.exceptionOrNull()
                        as BroadcastFailure
                assertEquals(code, expired.status)
                assertTrue(expired.reason.contains("another screen"))
                assertFalse(expired.reason.contains(screen))
            }
        } finally {
            server.shutdown()
        }
    }

    @Test
    fun loginAndDecoderAreIsolatedEvenOnTheSameConnection() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            var active = true
            val session =
                BroadcastTransport(this, { ChannelCredentials("test-bearer") { active } }, { true })
                    .session(channelBinding(server.url("/").toString()))
            val screen = id()
            val path = "/api/v1/live/screens/" + screen + "/index.m3u8?key=" + id()
            server.enqueue(
                MockResponse()
                    .setBody(
                        """{"status":"success","data":{"id":"$screen","manifest":"$path","start_at_beginning":false,"window_seconds":1800}}"""
                    )
            )
            val ticket = session.open(Tune(channel = id()))
            val request = server.takeRequest()
            assertEquals("/api/v1/live/screens", request.path)
            assertEquals("Bearer test-bearer", request.getHeader("Authorization"))
            val decoder = session.decoder(ticket)
            server.enqueue(MockResponse().setBody("#EXTM3U"))
            decoder.http.newCall(Request.Builder().url(decoder.url).build()).execute().close()
            assertNull(server.takeRequest().getHeader("Authorization"))
            active = false
            assertTrue(runCatching { session.schedule() }.isFailure)
            assertTrue(
                runCatching {
                        decoder.http
                            .newCall(Request.Builder().url(decoder.url).build())
                            .execute()
                            .close()
                    }
                    .isFailure
            )
            assertEquals(2, server.requestCount)
        } finally {
            server.shutdown()
        }
    }
}
