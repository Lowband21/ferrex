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
        let recorder = try response("recorder", Broadcast.Recorder.self)
        let channel = try XCTUnwrap(guide.channels.first)
        let current = try XCTUnwrap(channel.programmes.first)
        let ongoing = try XCTUnwrap(recorder.byAiring[current.id])
        XCTAssertEqual(ongoing.guideStatus, "Recording now")
        XCTAssertNil(ongoing.media)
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
        let edition = try XCTUnwrap(household.recordings.first)
        XCTAssertEqual(edition.shared, true)
        XCTAssertTrue(household.rules.isEmpty)
        XCTAssertNil(edition.protectionChange)
        XCTAssertEqual(saved.media?.file, edition.media?.file)
        let destination = try XCTUnwrap(recorder.destinations.first)
        let request = Broadcast.Command(op: "retain", recording: saved.id, library: destination.id)
        let data = try JSONEncoder().encode(request)
        let sent = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: String])
        XCTAssertEqual(sent, try XCTUnwrap(sample["retain"] as? [String: String]))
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
        channels = (1...5).map { number in
            var channel = station
            channel["id"] = "channel-\(number)"
            channel["name"] = "Northern Coast and Outer Islands Local Television"
            return channel
        }
        guide["channels"] = channels
        guide["total"] = channels.count
        func answer(_ value: Any) throws -> NativeResponse {
            let bytes = try JSONSerialization.data(withJSONObject: ["status": "success", "data": value])
            return NativeResponse(status: 200, body: bytes)
        }
        data.json.answer("api/v1/live/guide", try answer(guide))
        data.json.answer("api/v1/live/recordings", try answer(XCTUnwrap(sample["recorder"])))
        for tab in [BroadcastTab.guide, .recordings] {
            let content = BroadcastBrowser(service: service, navigator: navigator, initial: tab)
            try await fit(content, label: tab.rawValue)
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
    private func fit(_ content: some View, label: String) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        let frame = CGRect(x: 0, y: 0, width: 320, height: 640)
        let host = UIHostingController(rootView: content.environment(\.dynamicTypeSize, .accessibility2))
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
