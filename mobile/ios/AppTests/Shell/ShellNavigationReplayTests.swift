import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

final class ShellNavigationReplayTests: XCTestCase {
    /// Every phone navigation trace replays through the shell adapter, not just a
    /// bare handle: each step the shell publishes (revision, view, effects) is the
    /// corpus step, and every stored stack lands in the store of the account it
    /// belongs to, a sign-out's empty bytes removing the old account's.
    @MainActor
    func testEveryPhoneTraceReplaysThroughTheShellAdapter() throws {
        let traces = try PresentationCorpus.fixtures("navigation").filter {
            $0.json["kind"] as? String == "trace" && $0.json["form"] as? String == "phone"
        }
        XCTAssertGreaterThanOrEqual(traces.count, 15, "The corpus has its phone navigation traces")
        var persisted = 0
        for trace in traces {
            let events = try XCTUnwrap(try field(trace.json, "events") as? [Any], trace.name)
            let steps = try XCTUnwrap(try field(trace.json, "steps") as? [Any], trace.name)
            XCTAssertEqual(events.count, steps.count, trace.name)
            let store = ShellMemoryStore()
            var shell: PhoneShellModel?
            var bound: Authority?
            var stored: [ShellStoreScope: Data] = [:]
            for (index, pair) in zip(events, steps).enumerated() {
                let label = "\(trace.name) step \(index)"
                let timed = try object(pair.0)
                let event: NavEvent = try decode(field(timed, "event"))
                let now: Now = try decode(field(timed, "now"))
                let expected = try NavStep.fixture(pair.1)
                let actual: NavStep?
                if let shell {
                    actual = shell.apply(event, now: now)
                } else {
                    let first = PhoneShellModel(clock: FixedClock(), store: store, restoreReader: nil, first: event, at: now)
                    shell = first
                    actual = first.initialStep
                }
                XCTAssertEqual(actual, expected, label)
                let model = try XCTUnwrap(shell)
                XCTAssertEqual(model.revision, expected.revision, label)
                XCTAssertEqual(model.effects, expected.effects, label)
                if let view = expected.view {
                    XCTAssertEqual(model.view, view, label)
                }
                let previous = bound
                if case .bind(let authority) = event { bound = authority }
                for case .persist(_, let bytes) in expected.effects {
                    let owner = try XCTUnwrap(bound ?? previous, label)
                    stored[ShellStoreScope(server: owner.server, account: owner.account)] = bytes
                    persisted += 1
                }
            }
            for (scope, bytes) in stored {
                XCTAssertEqual(store.read(.navigation, scope: scope), bytes.isEmpty ? nil : bytes, trace.name)
            }
        }
        XCTAssertGreaterThan(persisted, 0, "The phone traces store stacks")
    }
}
