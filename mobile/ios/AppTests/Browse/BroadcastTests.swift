import SwiftUI
import UIKit
import XCTest
import FerrexFoundation
@testable import FerrexClient

private func broadcastSample() throws -> [String: Any] {
    #if SWIFT_PACKAGE
    let bundle = Bundle.module
    #else
    let bundle = Bundle(for: BroadcastTests.self)
    #endif
    let folder = try XCTUnwrap(bundle.url(forResource: "BroadcastCorpus", withExtension: nil))
    let data = try Data(contentsOf: folder.appendingPathComponent("series.json"))
    return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
}

final class BroadcastTests: XCTestCase {
    @MainActor
    func testChannelsOnlyOffersAuthorisedBroadcastDestinations() async throws {
        let fixture = CorpusDataFixture()
        await fixture.ready()
        let features = fixture.data.features
        let memory = features.channelGuide
        let service = BroadcastService(features: features, session: try XCTUnwrap(features.session))
        let path = "api/v1/live/guide"
        let sample = try broadcastSample()
        func answer(_ data: [String: Any]) throws -> NativeResponse {
            let body = try JSONSerialization.data(withJSONObject: ["status": "success", "data": data])
            return NativeResponse(status: 200, body: body)
        }
        var disabled = try XCTUnwrap(sample["recordings_only"] as? [String: Any])
        let archive = try answer(disabled)
        disabled["recordings_available"] = false
        var loading = try XCTUnwrap(sample["guide"] as? [String: Any])
        loading["channels"] = []
        loading["initializing"] = true
        loading["recordings_available"] = nil
        fixture.json.answer(path, try answer(disabled), NativeResponse(status: 404), NativeResponse(status: 403),
                            try answer(loading), archive, NativeResponse(status: 503))
        XCTAssertEqual(memory.broadcastAccess, .hidden)
        for expected in [Broadcast.Access.hidden, .hidden, .hidden, .live, .recordings, .hidden] {
            await memory.checkBroadcast(service)
            XCTAssertEqual(memory.broadcastAccess, expected)
        }
        XCTAssertEqual(BroadcastTab.available(.hidden), [])
        XCTAssertEqual(BroadcastTab.available(.recordings), [.recordings, .rules])
        XCTAssertEqual(BroadcastTab.available(.live), BroadcastTab.allCases)
        XCTAssertEqual(fixture.json.count(path), 6)
        XCTAssertTrue(fixture.json.requests.filter { $0.path == path }.allSatisfy {
            $0.method == .get && $0.query.contains(.init("limit", "0")) &&
                $0.query.contains(.init("channel", "00000000-0000-0000-0000-000000000000"))
        })
        XCTAssertEqual(fixture.json.count("api/v1/live/recordings"), 0)
        XCTAssertEqual(fixture.json.count("api/v1/live/screens"), 0)

        // A late reply must never reintroduce links for the next login.
        fixture.json.answer(path, try answer(loading))
        fixture.json.held.insert(path)
        let pending = Task { await memory.checkBroadcast(service) }
        await fixture.json.waitForHeldRequest()
        XCTAssertEqual(fixture.json.waitingCount, 1)
        fixture.data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        fixture.json.release()
        await pending.value
        XCTAssertFalse(memory === features.channelGuide)
        XCTAssertEqual(features.channelGuide.broadcastAccess, .hidden)
        XCTAssertEqual(memory.broadcastAccess, .hidden)
    }

    @MainActor
    func testLosingLiveAccessClosesTheGuideButPreservesAuthorisedRecordings() {
        let memory = ChannelGuideMemory()
        memory.setBroadcastAccess(.live)
        memory.broadcast = .guide
        memory.setBroadcastAccess(.recordings)
        XCTAssertNil(memory.broadcast)
        memory.broadcast = .recordings
        memory.setBroadcastAccess(.recordings)
        XCTAssertEqual(memory.broadcast, .recordings)
        memory.setBroadcastAccess(.hidden)
        XCTAssertNil(memory.broadcast)
    }

    @MainActor
    func testGuideRetriesBackOffSilentlyAndKeepAccessAndForegroundFailures() {
        var refresh = BroadcastRefresh()
        for failure in [NativeRequestError.unreachable, .http(status: 503), .closed] {
            refresh.finish(failure, automatic: true)
            XCTAssertTrue(refresh.failed)
            XCTAssertNil(refresh.issue)
        }
        refresh.finish(NativeRequestError.http(status: 403), automatic: true)
        XCTAssertNotNil(refresh.issue)
        refresh.finish(nil, automatic: true)
        XCTAssertFalse(refresh.failed)
        XCTAssertNil(refresh.issue)
        refresh.finish(NativeRequestError.http(status: 503), automatic: false)
        let issue = refresh.issue
        XCTAssertNotNil(issue)
        refresh.finish(NativeRequestError.unreachable, automatic: true)
        XCTAssertEqual(refresh.issue, issue)
        refresh.finish(nil, automatic: true)
        XCTAssertNil(refresh.issue)
    }

    func testPublicationAndFilingMatchTheServerSeriesFixture() throws {
        let sample = try broadcastSample()
        func response<T: Decodable>(_ name: String, _ type: T.Type) throws -> T {
            let data = try JSONSerialization.data(withJSONObject: XCTUnwrap(sample[name]))
            return try JSONDecoder().decode(type, from: data)
        }
        let guide = try response("guide", Broadcast.Guide.self)
        let shared = try XCTUnwrap(guide.sources.first)
        XCTAssertNil(shared.streams)
        XCTAssertEqual(shared.usage(loading: false), "1 in use")
        let archived = try response("recordings_only", Broadcast.Guide.self)
        XCTAssertTrue(archived.sources.isEmpty && archived.hasRecorder)
        XCTAssertEqual(archived.read_only, true)
        let recorder = try response("recorder", Broadcast.Recorder.self)
        let channel = try XCTUnwrap(guide.channels.first)
        let current = try XCTUnwrap(channel.programmes.first)
        for kind in ["programme", "series"] {
            var plan = Broadcast.Draft(channel: channel.id, source: channel.source, title: current.title,
                                       episodic: true, schedule: .init(kind: kind, programme: current.id))
            plan.expectedAiring = current.airTime
            let listing = try XCTUnwrap(plan.command.expected_airing)
            XCTAssertEqual(listing.season, 1)
            XCTAssertEqual(listing.episode, 2)
            XCTAssertTrue(listing.label.contains("S1 E2"))
        }
        let ongoing = try XCTUnwrap(recorder.byAiring[current.id])
        XCTAssertEqual(ongoing.guideStatus, "Recording now")
        XCTAssertNil(ongoing.media)
        XCTAssertEqual(recorder.recordingOn(channel.id, current: current.id)?.id, ongoing.id)
        XCTAssertEqual(recorder.recordingOn(channel.id, current: nil)?.id, ongoing.id)
        XCTAssertNil(recorder.recordingOn("unrelated", current: current.id))
        let tune = Broadcast.Tune(channel: channel.id, title: channel.name)
        let growing = Broadcast.Tune(recording: ongoing.id, title: ongoing.label)
        XCTAssertTrue(tune.unavailableMessage.contains("stream"))
        XCTAssertTrue(growing.unavailableMessage.contains("recording"))
        let protect = try XCTUnwrap(ongoing.protectionChange)
        XCTAssertEqual(protect.op, "protect")
        XCTAssertEqual(protect.recording, ongoing.id)
        XCTAssertEqual(protect.protected, !ongoing.protected)
        XCTAssertNil(channel.programmes.last?.new)
        XCTAssertEqual(recorder.rules.first?.schedule.new_only, true)
        let saved = try XCTUnwrap(recorder.recordings.last)
        XCTAssertEqual(saved.bytes, 4_394_000_000)
        XCTAssertEqual(saved.media?.item, saved.id)
        XCTAssertNotNil(saved.media?.series)
        XCTAssertNotNil(saved.protectionChange)
        let household = try response("household", Broadcast.Recorder.self)
        XCTAssertEqual(household.read_only, true)
        let edition = try XCTUnwrap(household.recordings.first)
        XCTAssertEqual(edition.shared, true)
        XCTAssertTrue(household.rules.isEmpty)
        XCTAssertNil(edition.protectionChange)
        let cards = recorder.cards()
        XCTAssertEqual(cards.map { $0.id }, [ongoing.id, saved.id])
        XCTAssertNil(cards.first?.mark)
        XCTAssertEqual(cards.last?.mark?.position_ms, 734_000)
        XCTAssertEqual(cards.last?.mark?.resume, true)
        XCTAssertEqual(household.cards().map { $0.id }, [saved.id])
        XCTAssertNil(household.cards().first?.mark)
        XCTAssertTrue(recorder.cards(genre: "news").isEmpty)
        XCTAssertEqual(channel.gapMinutes(from: current.start - 15 * 60), 15)
        XCTAssertEqual(channel.gapMinutes(from: current.end + 60), 60)
        XCTAssertEqual(channel.current(guide.now)?.id, current.id)
        XCTAssertEqual(channel.following(guide.now)?.id, channel.programmes.last?.id)
        XCTAssertEqual(channel.current(current.end)?.id, channel.programmes.last?.id)
        let slots = channel.slots(anchor: guide.anchor(fixed: false))
        XCTAssertEqual(slots.reduce(0) { $0 + $1.duration }, Broadcast.Filter.window)
        XCTAssertEqual(slots.last?.shows.count, 0)
        XCTAssertEqual(slots.last?.start, channel.programmes.last?.end)
        XCTAssertEqual(saved.media?.file, edition.media?.file)
        let destination = try XCTUnwrap(recorder.destinations.first)
        let request = Broadcast.Command(op: "retain", recording: saved.id, library: destination.id)
        let data = try JSONEncoder().encode(request)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: String])
        XCTAssertEqual(sent, try XCTUnwrap(sample["retain"] as? [String: String]))
    }

    func testGuideHoldsRepeatedHoursAndMatchesListingsToTheDecoder() throws {
        var zone = Calendar(identifier: .gregorian)
        zone.timeZone = try XCTUnwrap(TimeZone(identifier: "Europe/London"))
        func anchor(_ text: String) throws -> Int {
            let time = try XCTUnwrap(ISO8601DateFormatter().date(from: text))
            let now = Int(time.timeIntervalSince1970)
            let value = Broadcast.Guide(version: 1, now: now, start: now - 1800, end: now + 7200, total: 0,
                                        initializing: false, recordings_available: true, channels: [], sources: [])
            return value.anchor(fixed: false, calendar: zone)
        }
        let first = try anchor("2026-10-25T00:47:32Z")
        let second = try anchor("2026-10-25T01:47:32Z")
        XCTAssertEqual(second - first, 3600)
        XCTAssertEqual(first % 3600, 1800)
        let a = Date(timeIntervalSince1970: Double(first))
        let b = Date(timeIntervalSince1970: Double(second))
        XCTAssertEqual(otherBroadcastTime(a, in: zone.timeZone), b)
        XCTAssertEqual(otherBroadcastTime(b, in: zone.timeZone), a)
        XCTAssertNil(otherBroadcastTime(b.addingTimeInterval(3600), in: zone.timeZone))
        XCTAssertTrue(broadcastTime(first, zone: zone.timeZone).hasSuffix("+01:00"))
        XCTAssertTrue(broadcastTime(second, zone: zone.timeZone).hasSuffix("+00:00"))
        let json = """
        {"ended":false,"duration_ms":80000,"first_ms":110000,
         "air":{"channel":"c","station":"Field Notes","number":"6","now":192,
         "can_record":true,"own_recording":false,"listings":[
         {"start":100,"end":135,"title":"News"},{"start":140,"end":180,"title":"Film","subtitle":"Night tide"},
         {"start":180,"end":240,"title":"Weather","end_inferred":true}]}}
        """
        let signal = try JSONDecoder().decode(Broadcast.Signal.self, from: Data(json.utf8))
        let air = try XCTUnwrap(signal.air)
        let date = Date(timeIntervalSince1970: 134)
        XCTAssertEqual(air.playing(try XCTUnwrap(signal.playhead(date: date, behind: 0, elapsed: 0)))?.title, "News")
        let gap = try XCTUnwrap(signal.playhead(date: nil, behind: 55, elapsed: 0))
        XCTAssertNil(air.playing(gap))
        XCTAssertEqual(air.following(gap)?.title, "Film")
        XCTAssertEqual(air.following(gap)?.label, "Film · Night tide")
        XCTAssertEqual(air.playing(100)?.label, "News")
        var live = Broadcast.Draft(channel: air.channel, source: "TV", title: air.station, episodic: false,
                                   schedule: .init(kind: "now"))
        XCTAssertEqual(live.command.schedule?.seconds, 3600)
        live.expectedAiring = air.playing(air.now)
        let request = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(live.command)) as? [String: Any])
        let checked = try XCTUnwrap(request["expected_airing"] as? [String: Any])
        XCTAssertEqual(checked["title"] as? String, "Weather")
        XCTAssertEqual(checked["end"] as? Int, 240)
        XCTAssertEqual(checked["end_inferred"] as? Bool, true)
        XCTAssertTrue(broadcastEnd(start: 180, end: 240, inferred: live.expectedAiring?.end_inferred).hasSuffix(" (estimated)"))
        XCTAssertNil(live.command.schedule?.seconds)
        XCTAssertEqual(request["request"] as? String, live.command.request)
        live.expectedAiring = nil
        live.listing = .init(start: 180, end: 240)
        XCTAssertNil(live.command.expected_airing)
        XCTAssertNil(live.command.schedule?.seconds)
        XCTAssertEqual(air.playing(try XCTUnwrap(signal.playhead(date: nil, behind: 15, elapsed: 5)))?.title, "Weather")
    }

    func testChoosingOneAiringSendsOnlyTheReviewedBookings() throws {
        let fixture = try broadcastSample()
        let data = try JSONSerialization.data(withJSONObject: XCTUnwrap(fixture["competition"]))
        var schedule = try JSONDecoder().decode(Broadcast.Recorder.self, from: data)
        let job = try XCTUnwrap(schedule.recordings.first)
        let choice = try XCTUnwrap(schedule.alternatives(job).first)
        XCTAssertFalse(job.bookingTime.contains("padding"))
        let other = try XCTUnwrap(schedule.recordings.first { $0.id == choice.skip.id })
        XCTAssertTrue(other.bookingTime.hasSuffix("(with padding)"))
        XCTAssertEqual(airingChoiceLabel(keep: job.label, skip: other.label), "Record Match Report instead")
        for title in ["News", " NEWS ", "An exceptionally long programme", ""] {
            XCTAssertEqual(airingChoiceLabel(keep: title, skip: "News"), "Compare airings")
        }
        let command = try JSONEncoder().encode(choice.command)
        let sent = try JSONSerialization.jsonObject(with: command) as? NSDictionary
        XCTAssertEqual(try XCTUnwrap(sent), try XCTUnwrap(fixture["record_instead"] as? NSDictionary))
        schedule.read_only = true
        XCTAssertTrue(schedule.alternatives(job).isEmpty)
    }

    func testSummaryReviewsOnlyTheRuleThatWasSaved() throws {
        let fixture = try broadcastSample()
        var data = try XCTUnwrap(fixture["recorder"] as? [String: Any])
        var jobs = try XCTUnwrap(data["recordings"] as? [[String: Any]])
        var conflict = jobs[0]
        conflict["status"] = "conflict"
        conflict["rule"] = "separate"
        conflict["id"] = "elsewhere"
        jobs.insert(conflict, at: 0)
        data["recordings"] = jobs
        func receipt(_ id: String) throws -> Broadcast.Receipt {
            var reply = data
            reply["saved_rule"] = id
            let encoded = try JSONSerialization.data(withJSONObject: reply)
            return try JSONDecoder().decode(Broadcast.Recorder.self, from: encoded).receipt
        }
        let ours = try receipt(XCTUnwrap(jobs[1]["rule"] as? String))
        XCTAssertNil(ours.review)
        XCTAssertTrue(ours.text.contains("Northern Coast"))
        XCTAssertEqual(try receipt("separate").review, "elsewhere")
    }

    func testChannelStepsCrossPagesWithinTheFilteredLineup() throws {
        let first = Broadcast.Filter(search: "coast", favourites: true, start: 1_800_000_000)
        let previous = try XCTUnwrap(first.adjacent(index: 0, delta: -1, total: 81))
        var last = first
        last.offset = 80
        XCTAssertEqual(previous.page, last)
        XCTAssertEqual(previous.index, 0)
        XCTAssertEqual(last.adjacent(index: 0, delta: 1, total: 81)?.page, first)
        XCTAssertEqual(last.adjacent(index: 0, delta: -1, total: 81)?.index, 39)
        XCTAssertNil(last.adjacent(index: 0, delta: 1, total: 40))
        XCTAssertNil(first.adjacent(index: 0, delta: 1, total: 1))
    }

    func testTicketIsBoundToTheReturnedScreenAndNeverAnAbsoluteAddress() throws {
        let screen = UUID().uuidString.lowercased()
        let key = UUID().uuidString.lowercased()
        let path = "/api/v1/live/screens/\(screen)/index.m3u8?key=\(key)"
        func decode(_ value: String, growing: Bool = true) throws -> Broadcast.Ticket {
            let data = try JSONSerialization.data(withJSONObject: [
                "id": screen, "manifest": value, "start_at_beginning": growing, "window_seconds": 7200
            ] as [String: Any])
            return try JSONDecoder().decode(Broadcast.Ticket.self, from: data)
        }
        let ticket = try decode(path)
        XCTAssertEqual(ticket.screen, UUID(uuidString: screen))
        XCTAssertTrue(ticket.fromStart)
        XCTAssertEqual(ticket.observation(36_412), [.init("position_ms", "36412")])
        XCTAssertTrue(ticket.observation(nil).isEmpty)
        XCTAssertTrue(ticket.observation(0).isEmpty)
        XCTAssertTrue(try decode(path, growing: false).observation(36_412).isEmpty)
        XCTAssertFalse(String(reflecting: ticket).contains(key))
        for value in ["https://other.invalid" + path, "//other" + path,
                      path.replacingOccurrences(of: screen, with: key), path + "&other=1",
                      path.replacingOccurrences(of: "/index", with: "/%2E%2E/index")] {
            XCTAssertThrowsError(try decode(value))
        }
    }

    func testTimerEndAcrossMidnightKeepsElapsedMinutesWhenStartMoves() {
        var timer = Broadcast.Draft(channel: "station", source: "source", title: "Late news",
                                    episodic: false, schedule: .init(kind: "timer"))
        let midnight = Date(timeIntervalSince1970: 1_800_057_600)
        timer.start = midnight.addingTimeInterval(-600)
        timer.end = midnight.addingTimeInterval(1920)
        XCTAssertEqual(timer.minutes, 42)
        timer.start = midnight
        XCTAssertEqual(timer.end, midnight.addingTimeInterval(2520))
        XCTAssertEqual(timer.command.schedule?.end, Int(timer.end.timeIntervalSince1970))
        timer.end = midnight
        XCTAssertEqual(timer.minutes, 1)
        timer.end = midnight.addingTimeInterval(90000)
        XCTAssertEqual(timer.minutes, 1440)
    }

    func testWeekdaysStayInLocalTimeWithOneSaveIdentity() throws {
        var timer = Broadcast.Draft(channel: "station", source: "source", title: " Afternoon ",
                                    episodic: false, schedule: .init(kind: "timer"))
        timer.days = [7, 4, 1]
        timer.minutes = 35
        timer.start = Date(timeIntervalSince1970: 1_800_000_000)
        timer.options.keep_latest = 3
        XCTAssertTrue(timer.seriesDestination)
        let first = timer.command
        XCTAssertEqual(first.schedule?.weekdays, [1, 4, 7])
        XCTAssertEqual(first.schedule?.zone, TimeZone.current.identifier)
        XCTAssertEqual(first.schedule?.end, 1_800_002_100)
        XCTAssertEqual(first.schedule?.title, "Afternoon")
        XCTAssertEqual(first.options?.keep_latest, 3)
        XCTAssertEqual(first.request, timer.command.request)
        timer.rule = "existing"
        XCTAssertNil(timer.command.schedule)
        XCTAssertEqual(timer.command.op, "revise")
        XCTAssertNil(timer.command.request)
        XCTAssertNil(timer.command.new_only)
        var series = Broadcast.Draft(channel: "channel", source: "provider", title: "Show", episodic: true,
                                     schedule: .init(kind: "series", new_only: true), rule: "rule")
        series.schedule.new_only = false
        XCTAssertEqual(series.command.new_only, false)
        XCTAssertEqual(series.command.rule, "rule")
        XCTAssertNil(series.command.schedule)
    }

    func testGrowingRecordingUsesJustItsFerrexID() throws {
        let body = try JSONEncoder().encode(Broadcast.Tune(recording: "recording-id", title: "Private title"))
        let wire = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: String])
        XCTAssertEqual(wire, ["kind": "recording", "recording": "recording-id"])
        XCTAssertThrowsError(try JSONEncoder().encode(Broadcast.Tune(channel: "both", recording: "both", title: "")))
    }

    func testOtherShowingsResetTheWeekAndKeepTheHiddenStationChoice() {
        var last = Broadcast.Filter(search: "old", favourites: true, start: 1_800_000_000, offset: 40)
        XCTAssertEqual(last.showings(of: " Coast "), Broadcast.Filter(search: "Coast"))
        last.hidden = true
        let title = String(repeating: "🌊", count: 175)
        XCTAssertEqual(last.showings(of: title), Broadcast.Filter(search: String(title.prefix(160)), hidden: true))
    }

    func testGuideWithoutEpisodeEvidenceIsNotNew() throws {
        let answer = Data(#"{"id":"airing","start":2100,"end":5000,"title":"News","genre":"news","categories":[]}"#.utf8)
        let airing = try JSONDecoder().decode(Broadcast.Airing.self, from: answer)
        XCTAssertNil(airing.new)
        XCTAssertEqual(airing.context, "")
    }
}

final class BroadcastLayoutTests: XCTestCase {
    @MainActor
    func testGuideRecorderAndTimerScrollAtAccessibilitySizesWithoutOpeningAStream() async throws {
        let data = CorpusDataFixture()
        await data.ready()
        let service = BroadcastService(features: data.data.features, session: try XCTUnwrap(data.data.featureSession))
        let shell = PhoneShellModel(clock: FixedClock(), store: nil, restoreReader: nil)
        let navigator = PhoneShellBrowseNavigator(shell: shell)
        let sample = try broadcastSample()
        var guide = try XCTUnwrap(sample["guide"] as? [String: Any])
        var channels = try XCTUnwrap(guide["channels"] as? [[String: Any]])
        let station = try XCTUnwrap(channels.first)
        let stations = ["Field Notes", "City News", "World Culture", "Arenas",
                        "Northern Coast and Outer Islands Local Television"]
        let shows = [["News at eight", "Storm watch"], ["Mountain stage", "The return"],
                     ["Cycling live", "Debrief"], ["Coastal birds", "Into the reed beds"]]
        let lengths = [1150, 2500, 4400, 3200]
        channels = [station]
        for (offset, names) in shows.enumerated() {
            let number = offset + 2
            var channel = station
            channel["id"] = "channel-\(number)"
            channel["name"] = stations[number - 1]
            channel["number"] = String(number + 6)
            channel["favourite"] = number == 3
            var listings: [[String: Any]] = []
            for (index, title) in names.enumerated() {
                let start = 1_799_999_600 + index * lengths[offset]
                let genre = number == 2 ? "news" : "other"
                let listing: [String: Any] = [
                    "id": "\(number)-\(index)", "title": title, "genre": genre,
                    "categories": [String](), "start": start, "end": start + lengths[offset],
                ]
                listings.append(listing)
            }
            channel["programmes"] = listings
            channels.append(channel)
        }
        guide["channels"] = channels
        guide["total"] = channels.count
        func answer(_ value: Any) throws -> NativeResponse {
            let bytes = try JSONSerialization.data(withJSONObject: ["status": "success", "data": value])
            return NativeResponse(status: 200, body: bytes)
        }
        data.json.answer("api/v1/live/guide", try answer(guide))
        // A full shelf also needs to scroll at ordinary text sizes.
        var recorder = try XCTUnwrap(sample["recorder"] as? [String: Any])
        var recordings = try XCTUnwrap(recorder["recordings"] as? [[String: Any]])
        let finished = try XCTUnwrap(recordings.first { ($0["status"] as? String) == "completed" })
        for (name, genre) in [("City News", "news"), ("Harbour Lights", "film"), ("Cycling live", "sport")] {
            var recording = finished
            var listing = try XCTUnwrap(recording["programme"] as? [String: Any])
            listing["id"] = "air-\(genre)"
            listing["title"] = name
            listing["genre"] = genre
            for key in ["season", "episode", "subtitle", "new"] { listing[key] = nil }
            recording["programme"] = listing
            recording["id"] = "job-\(genre)"
            recording["media"] = ["item": "item-\(genre)", "library": "movies", "file": "file-\(genre)"]
            recording["protected"] = false
            recordings.append(recording)
        }
        recorder["recordings"] = recordings
        data.json.answer("api/v1/live/recordings", try answer(recorder))
        for tab in [BroadcastTab.guide, .recordings] {
            let content = BroadcastBrowser(service: service, navigator: navigator, initial: tab)
            try await fit(content, label: tab.rawValue)
            try await fit(content, label: tab.rawValue, width: 390, height: 844, type: .large)
            if tab == .guide {
                try await fit(content, label: "Landscape", width: 844, height: 390, type: .large)
            }
        }
        var timer = Broadcast.Draft(channel: "station", source: "source", title: "Northern Coast and Outer Islands",
                                    episodic: false, schedule: .init(kind: "timer"))
        timer.days = [1, 2, 3, 4, 5]
        timer.options.keep_latest = 3
        try await fit(BroadcastEditor(draft: timer, destinations: []) { _ in XCTFail("Unexpected edit") },
                      label: "Weekday timer")
        XCTAssertGreaterThanOrEqual(data.json.count("api/v1/live/recordings"), 2)
        XCTAssertTrue(data.json.requests.allSatisfy { $0.method == .get })
        XCTAssertEqual(data.json.count("api/v1/live/screens"), 0)
    }

    @MainActor
    func testAccessibilitySectionMenuKeepsItsTitleOnOneLine() {
        for tab in BroadcastTab.allCases {
            for type in [DynamicTypeSize.accessibility2, .accessibility5] {
                let menu = BroadcastTabMenu(tab: .constant(tab)).environment(\.dynamicTypeSize, type)
                let host = UIHostingController(rootView: menu)
                // 320 points minus the outer margins, back and refresh controls and gaps.
                let size = host.sizeThatFits(in: CGSize(width: 176, height: 460))
                XCTAssertLessThanOrEqual(size.width, 177, tab.rawValue)
                XCTAssertGreaterThanOrEqual(size.height, 44, tab.rawValue)
                XCTAssertLessThanOrEqual(size.height, 72, tab.rawValue)
            }
        }
    }

    @MainActor
    func testDelayedProgrammesAndJumpFitBesideOneAnotherInLandscape() throws {
        let air = Broadcast.OnAir(channel: "7", station: "City News", number: "7", now: 1_800_000_300,
                                  can_record: true, own_recording: false, listings: [
            .init(title: "Along the Coast", subtitle: "Headlands", start: 1_799_998_200, end: 1_800_000_000),
            .init(title: "Evening report", subtitle: nil, start: 1_800_000_000, end: 1_800_003_600),
        ])
        let reading = try XCTUnwrap(BroadcastReadout(air: air, at: air.now - 600, now: air.now, ended: false))
        XCTAssertEqual(reading.title, "Along the Coast · Headlands")
        XCTAssertTrue(reading.following?.hasPrefix("Live now") == true)
        XCTAssertTrue(reading.following?.hasSuffix("Evening report") == true)
        let ended = try XCTUnwrap(BroadcastReadout(air: air, at: air.now - 600, now: air.now, ended: true))
        XCTAssertTrue(ended.following?.hasPrefix("Next") == true)
        let bar = BroadcastControls(behind: 600, growing: false, ended: false, rewind: {}, beginning: {},
                                    jump: {}, reading: reading)
        for width: CGFloat in [320, 390, 536, 720] {
            let horizontal = width > 500
            let content = bar.environment(\.verticalSizeClass, horizontal ? .compact : .regular)
                .environment(\.dynamicTypeSize, .large)
                .padding(.horizontal, 16).padding(.vertical, 8)
                .preferredColorScheme(.dark).foregroundStyle(.white).background(.black)
            let host = UIHostingController(rootView: content)
            let size = host.sizeThatFits(in: CGSize(width: width, height: 640))
            XCTAssertLessThanOrEqual(size.width, width + 1)
            XCTAssertGreaterThanOrEqual(size.height, 60)
            XCTAssertLessThanOrEqual(size.height, horizontal ? 84 : 214)
        }
        let accessible = UIHostingController(rootView:
            bar.environment(\.verticalSizeClass, .regular).environment(\.dynamicTypeSize, .accessibility2)
                .padding(.horizontal, 16))
        let size = accessible.sizeThatFits(in: CGSize(width: 320, height: 640))
        XCTAssertLessThanOrEqual(size.width, 321)
        XCTAssertLessThanOrEqual(size.height, 320)
    }

    @MainActor
    func testGrowingPlaybackBarFitsPortraitAndLandscape() {
        let bar = BroadcastControls(behind: 5700, growing: true, ended: false, rewind: {}, beginning: {}, jump: {})
        for width: CGFloat in [256, 660] {
            let host = UIHostingController(rootView: bar.environment(\.dynamicTypeSize, .accessibility2))
            let size = host.sizeThatFits(in: CGSize(width: width, height: 640))
            XCTAssertGreaterThanOrEqual(size.height, 44)
            XCTAssertLessThanOrEqual(size.width, width + 1)
        }
    }

    @MainActor
    private func fit(_ content: some View, label: String, width: CGFloat = 320, height: CGFloat = 640,
                     type: DynamicTypeSize = .accessibility2) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        let frame = CGRect(x: 0, y: 0, width: width, height: height)
        let host = UIHostingController(rootView: content.environment(\.dynamicTypeSize, type))
        let parent = UIViewController()
        window.rootViewController = parent
        window.isHidden = false
        parent.addChild(host)
        host.view.frame = frame
        parent.view.addSubview(host.view)
        host.didMove(toParent: parent)
        defer { window.isHidden = true }
        func page(in view: UIView) -> UIScrollView? {
            if let scroll = view as? UIScrollView, scroll.bounds.width >= 300 { return scroll }
            for child in view.subviews {
                if let scroll = page(in: child) { return scroll }
            }
            return nil
        }
        // Wait for both reads and the lazy rows' next layout pass.
        for _ in 0..<100 {
            try await Task.sleep(for: .milliseconds(20))
            host.view.setNeedsLayout()
            host.view.layoutIfNeeded()
            if let scroll = page(in: host.view), scroll.contentSize.height > scroll.bounds.height {
                XCTAssertLessThanOrEqual(scroll.contentSize.width, scroll.bounds.width + 1, label)
                XCTAssertLessThanOrEqual(scroll.bounds.width, frame.width + 1, label)
                return
            }
        }
        XCTFail("Missing scrollable content for \(label)")
    }
}
