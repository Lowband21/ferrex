package com.ferrex.android.core.broadcast

import com.ferrex.android.core.channels.ChannelCredentials
import com.ferrex.android.core.channels.channelBinding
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
            assertTrue(archived.sources.isEmpty() && archived.hasRecorder)
            assertFalse(archived.copy(recordings_available = false).hasRecorder)
            assertTrue(schedule.rules.single().newOnly)
            assertEquals(station.programmes.first(), schedule.recordings.first().programme)
            assertNull(station.programmes.last().new)
            val saved = schedule.recordings.last()
            val household = session.schedule()
            assertTrue(household.rules.isEmpty())
            val edition = household.recordings.single()
            assertFalse(saved.shared)
            assertTrue(edition.shared && !edition.protected)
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
