import XCTest
import Foundation
import FerrexPresentationCore
import FerrexPresentationFfi

final class CorpusReplayTests: XCTestCase {
    @MainActor
    func testEveryPresentationFixtureThroughSwiftFFI() async throws {
        #if SWIFT_PACKAGE
        let bundle = Bundle.module
        #else
        let bundle = Bundle(for: CorpusReplayTests.self)
        #endif
        let root = try XCTUnwrap(bundle.url(forResource: "Corpus", withExtension: nil))
        let enumerator = try XCTUnwrap(FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil))
        let files = enumerator.compactMap { $0 as? URL }.filter { $0.pathExtension == "json" }.sorted { $0.path < $1.path }
        XCTAssertGreaterThanOrEqual(files.count, 328, "The canonical corpus must be bundled, not a subset")
        for file in files {
            do {
                let json = try object(JSONSerialization.jsonObject(with: Data(contentsOf: file)))
                let version: UInt32 = try decode(field(json, "version"))
                XCTAssertEqual(version, 1, file.lastPathComponent)
                try replay(json, area: file.deletingLastPathComponent().lastPathComponent, name: file.lastPathComponent)
            } catch {
                XCTFail("\(file.lastPathComponent): \(error)")
            }
        }
    }

    @MainActor
    private func replay(_ fixture: [String: Any], area: String, name: String) throws {
        let kind: String = try decode(field(fixture, "kind"))
        switch (area, kind) {
        case ("play-intent", "trace"):
            let handle = PlayIntentHandle()
            try trace(fixture, name: name, step: handle.step)
        case ("navigation", "trace"):
            let handle = NavigationHandle(form: try decode(field(fixture, "form")))
            try trace(fixture, name: name, step: handle.step)
        case ("detail-page", "trace"):
            let handle = DetailPageHandle()
            try trace(fixture, name: name, step: handle.step)
        case ("collection-save", "trace"):
            let handle = CollectionSaveHandle(pageSize: try decode(field(fixture, "page_size")))
            try trace(fixture, name: name, step: handle.step)
        case ("connection-lifecycle", "trace"):
            let handle = ConnectionLifecycleHandle()
            try trace(fixture, name: name, step: handle.step)
        case ("connection-lifecycle", "composition"):
            let life = ConnectionLifecycleHandle()
            let save = CollectionSaveHandle(pageSize: try decode(field(fixture, "page_size")))
            let events = try array(field(fixture, "events"))
            let steps = try array(field(fixture, "steps"))
            XCTAssertEqual(events.count, steps.count, name)
            for (timedValue, expectedValue) in zip(events, steps) {
                let timed = try object(timedValue), expected = try object(expectedValue)
                let target: String = try decode(field(timed, "target"))
                XCTAssertEqual(target, try String.fixture(field(expected, "target")), name)
                let now: Now = try decode(field(timed, "now"))
                switch target {
                case "lifecycle":
                    XCTAssertEqual(life.step(event: try decode(field(timed, "event")), now: now),
                                   try ConnectionLifecycleStep.fixture(field(expected, "step")), name)
                case "save":
                    XCTAssertEqual(save.step(event: try decode(field(timed, "event")), now: now),
                                   try CollectionSaveStep.fixture(field(expected, "step")), name)
                default: throw FixtureError.invalid("Unknown composition target")
                }
            }
        case ("access-lease", "verification"):
            let actual = validateAccessVerification(snapshot: try decode(field(fixture, "snapshot")),
                lease: try decode(field(fixture, "lease")), receipt: try decode(field(fixture, "receipt")),
                session: try decode(field(fixture, "session")), now: try decode(field(fixture, "now")))
            XCTAssertEqual(actual, try AccessVerdict.fixture(field(fixture, "verdict")), name)
        case ("play-intent", "progress"):
            let fact: ProgressFact = try decode(field(fixture, "fact"))
            let policy: ResumePolicy = try decode(field(fixture, "policy"))
            XCTAssertEqual(startChoice(fact: fact, policy: policy), try StartChoice.fixture(field(fixture, "start_choice")), name)
            XCTAssertEqual(episodeWatch(fact: fact, policy: policy), try EpisodeWatch.fixture(field(fixture, "episode_watch")), name)
            XCTAssertEqual(progressLabel(fact: fact, policy: policy), try Optional<CopyText>.fixture(field(fixture, "progress_label")), name)
        case ("play-intent", "next_episode"):
            let rows: [EpisodeRow] = try decode(field(fixture, "rows"))
            let server: String? = try decode(field(fixture, "server_playable"))
            var scan = EpisodeScan(server: rows.first { $0.media == server }, inProgress: nil, unwatched: nil, first: nil, read: 0)
            var next: String?
            for value in try array(field(fixture, "windows")) {
                let expected = try object(value)
                let lower = Int(scan.read)
                let items = Array(rows[lower..<min(rows.count, lower + Int(windowMax()))])
                let step = nextEpisodeWindow(scan: scan, rows: items)
                XCTAssertEqual(step.scan.read, try UInt32.fixture(field(expected, "read")), name)
                XCTAssertEqual(step.next, try Optional<String>.fixture(field(expected, "next")), name)
                XCTAssertEqual(step.settled, try Bool.fixture(field(expected, "settled")), name)
                scan = step.scan
                next = step.next
            }
            XCTAssertEqual(next, try Optional<String>.fixture(field(fixture, "expected")), name)
        case ("navigation", "envelope"):
            let envelope: ShellEnvelope = try decode(field(fixture, "envelope"))
            let bytes: Data = try decode(field(fixture, "bytes"))
            XCTAssertEqual(shellEnvelopeEncode(envelope: envelope), bytes, name)
            XCTAssertEqual(shellEnvelopeDecode(bytes: bytes), try ShellEnvelope.fixture(field(fixture, "decoded")), name)
        case ("navigation", "rejected"):
            for value in try array(field(fixture, "cases")) {
                let item = try object(value)
                XCTAssertNil(shellEnvelopeDecode(bytes: try decode(field(item, "bytes"))), name)
            }
        default: throw FixtureError.invalid("Unhandled fixture: \(area)/\(kind)")
        }
    }

    private func array(_ value: Any) throws -> [Any] {
        guard let values = value as? [Any] else { throw FixtureError.invalid("Expected array") }
        return values
    }

    private func trace<Event: FixtureDecodable, Step: FixtureDecodable & Equatable>(
        _ fixture: [String: Any], name: String, step: (Event, Now) -> Step
    ) throws {
        let events = try array(field(fixture, "events")), steps = try array(field(fixture, "steps"))
        XCTAssertEqual(events.count, steps.count, name)
        for (index, pair) in zip(events, steps).enumerated() {
            let timed = try object(pair.0)
            let actual = step(try decode(field(timed, "event")), try decode(field(timed, "now")))
            XCTAssertEqual(actual, try Step.fixture(pair.1), "\(name) step \(index)")
        }
    }
}
