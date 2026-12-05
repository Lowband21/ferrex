import XCTest
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// The detail-page corpus (`fixtures/presentation/detail-page`) replayed
/// through the slice's adapter: `DetailPageController` steps the real handle,
/// and `DetailActionLayout` places what it renders.
final class DetailControllerCorpusTests: XCTestCase {
    @MainActor
    func testEveryDetailTraceReplaysThroughTheControllerAndPlacesEveryActionOnce() throws {
        let traces = try PresentationCorpus.fixtures("detail-page").filter { $0.json["kind"] as? String == "trace" }
        XCTAssertGreaterThanOrEqual(traces.count, 20, "The detail-page corpus is bundled")
        var views = 0
        for trace in traces {
            let controller = DetailPageController(clock: FixedClock())
            let events = try XCTUnwrap(try field(trace.json, "events") as? [Any], trace.name)
            let steps = try XCTUnwrap(try field(trace.json, "steps") as? [Any], trace.name)
            XCTAssertEqual(events.count, steps.count, trace.name)
            for (index, (timed, expected)) in zip(events, steps).enumerated() {
                let event: DetailPageEvent = try decode(field(try object(timed), "event"))
                let step = controller.step(event)
                XCTAssertEqual(step, try DetailPageStep.fixture(expected), "\(trace.name) step \(index)")
                XCTAssertEqual(controller.revision, step.revision, "\(trace.name) step \(index)")
                guard let view = step.view else { continue }
                views += 1
                XCTAssertEqual(controller.view, view, "\(trace.name) step \(index)")
                assertPlacement(view, "\(trace.name) step \(index)")
            }
        }
        XCTAssertGreaterThan(views, 20, "Every trace publishes views to place")
    }

    @MainActor
    func testShowStepsOnlyWhenFactsChangeAndStaleTapsDoNothing() throws {
        let controller = DetailPageController(clock: FixedClock())
        let plan = DetailPagePlanner.plan(DetailPlanInput(item: DetailFixtures.movieItem, record: .movie(DetailFixtures.movie),
                                                          watch: DetailFixtures.movieInProgress,
                                                          readiness: DetailFixtures.online))
        controller.show(plan.facts)
        controller.show(plan.facts)
        XCTAssertEqual(controller.revision, 1, "Equal facts are not shown twice")
        let resume = try XCTUnwrap(controller.view?.actions.first)
        XCTAssertEqual(resume.kind, .resume)

        let offline = DetailPagePlanner.plan(DetailPlanInput(
            item: DetailFixtures.movieItem, record: .movie(DetailFixtures.movie), watch: DetailFixtures.movieInProgress,
            readiness: Readiness(networkActions: false, networkMessage: nil, substrate: true)))
        controller.show(offline.facts)
        XCTAssertEqual(controller.revision, 2)
        XCTAssertEqual(controller.activate(.resume, shownAt: 1), [], "A tap rendered at an older revision is dropped")
        XCTAssertEqual(controller.activate(.resume, shownAt: 2), [], "A disabled action does nothing")
        controller.show(plan.facts)
        XCTAssertEqual(controller.activate(.resume, shownAt: 3),
                       [.play(subject: .item, start: .at(seconds: 754), mpv: false)])
    }

    /// Every action Rust rendered is placed exactly once, the primary start
    /// leads, and disabled actions keep Rust's reason.
    @MainActor
    private func assertPlacement(_ view: DetailPageView, _ context: String,
                                 file: StaticString = #filePath, line: UInt = #line) {
        let layout = DetailActionLayout(actions: view.actions)
        XCTAssertEqual(layout.all.count, view.actions.count, context, file: file, line: line)
        XCTAssertEqual(Set(layout.all.map(\.kind)), Set(view.actions.map(\.kind)), context, file: file, line: line)
        XCTAssertEqual(layout.primary, view.actions.first(where: { $0.group == .playback && $0.role == .primary }),
                       context, file: file, line: line)
        if let toggle = layout.watchToggle {
            XCTAssertTrue(toggle.kind == .markWatched || toggle.kind == .markUnwatched, context, file: file, line: line)
        }
        XCTAssertTrue(layout.overflow.allSatisfy { $0.kind != .retryWatch && $0.kind != .retryWatchWrite },
                      context, file: file, line: line)
        for action in view.actions + view.recovery where !action.isEnabled {
            XCTAssertFalse(action.disabledReason?.isEmpty ?? true, "\(context): \(action.kind) says why", file: file, line: line)
        }
    }
}
