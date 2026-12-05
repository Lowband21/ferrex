import Foundation
import XCTest
import FerrexPresentationCore
@testable import FerrexClient

/// The canonical presentation corpus (`fixtures/presentation`), which build.py
/// bundles into FerrexClientTests as `PresentationCorpus` (with `RemoteCorpus`
/// beside it). Values decode through the staged typed readers
/// (`AppTests/Generated`), so every replay crosses the real FFI types.
enum PresentationCorpus {
    struct Fixture {
        let name: String
        let json: [String: Any]
    }

    /// Every fixture of one corpus area (`navigation`, `detail-page`, ...), by name.
    static func fixtures(_ area: String) throws -> [Fixture] {
        let root = try XCTUnwrap(bundle.url(forResource: "PresentationCorpus", withExtension: nil),
                                 "The presentation corpus is not bundled into FerrexClientTests")
        let files = try FileManager.default
            .contentsOfDirectory(at: root.appendingPathComponent(area, isDirectory: true), includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "json" }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
        return try files.map { file in
            Fixture(name: file.lastPathComponent, json: try object(JSONSerialization.jsonObject(with: Data(contentsOf: file))))
        }
    }

    private static var bundle: Bundle {
        #if SWIFT_PACKAGE
        Bundle.module
        #else
        Bundle(for: CorpusBundleAnchor.self)
        #endif
    }
}

private final class CorpusBundleAnchor {}

/// Replays one `trace` fixture through a real handle's `step`, comparing every
/// step (revision, view, effects, wake) with the corpus.
func replayTrace<Event: FixtureDecodable, Step: FixtureDecodable & Equatable>(
    _ fixture: PresentationCorpus.Fixture, step: (Event, Now) -> Step,
    file: StaticString = #filePath, line: UInt = #line
) throws {
    guard let events = try field(fixture.json, "events") as? [Any],
          let steps = try field(fixture.json, "steps") as? [Any] else {
        throw FixtureError.invalid("\(fixture.name): a trace needs events and steps")
    }
    XCTAssertEqual(events.count, steps.count, fixture.name, file: file, line: line)
    for (index, (timedValue, expected)) in zip(events, steps).enumerated() {
        let timed = try object(timedValue)
        let actual = step(try decode(field(timed, "event")), try decode(field(timed, "now")))
        XCTAssertEqual(actual, try Step.fixture(expected), "\(fixture.name) step \(index)", file: file, line: line)
    }
}

/// A fixed host time; navigation and these tests never depend on its value.
struct FixedClock: PresentationClock {
    func now() -> Now {
        Now(monoUs: 1_000_000, unixMs: 1_762_700_000_000)
    }
}
