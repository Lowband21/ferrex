import XCTest
@testable import FerrexFoundation

final class PlaybackStartupProbeTests: XCTestCase {
    @MainActor
    func testPlayTapIncludesLookupAndBothAttemptsButPlayingDoesNotClaimDisplay() async {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let timeline = PlaybackStartupProbe(probes: probes)
        let tap = probes.playStart()
        input.advance(by: .milliseconds(230))
        tap.finish()
        timeline.start(tap)
        timeline.chose(.primary)
        input.advance(by: .milliseconds(70))
        timeline.stop(.failed)
        timeline.start(tap)
        timeline.chose(.local)
        input.advance(by: .milliseconds(300))
        timeline.milestone(.playerReady)
        timeline.milestone(.admission)
        timeline.waiting(true, playing: false)
        input.advance(by: .milliseconds(200))
        timeline.waiting(false, playing: true)
        XCTAssertEqual(timeline.readiness.readyMS, 600)
        XCTAssertEqual(timeline.readiness.playingMS, 800)
        XCTAssertNil(timeline.readiness.displayMS)
        input.advance(by: .milliseconds(100))
        timeline.milestone(.displayedPicture)
        for _ in 0..<10_000 {
            timeline.waiting(false, playing: true)
            timeline.milestone(.displayedPicture)
        }
        XCTAssertEqual(timeline.readiness.displayMS, 900)
        XCTAssertEqual(input.events.map(\.phase), [.playRequest, .admission, .playerReady, .admission,
                                                   .bufferingProxy, .playing, .displayedPicture])
        XCTAssertEqual(input.events.map(\.elapsedMS), [230, 300, 600, 600, 200, 800, 900])
        XCTAssertEqual(input.events[1].outcome, .failed)
        XCTAssertEqual(input.events[1].engine, .primary)
        XCTAssertEqual(input.events.last?.engine, .local)
        timeline.stop()
        XCTAssertEqual(timeline.readiness, PlaybackReadiness())
        timeline.milestone(.displayedPicture)
        XCTAssertEqual(input.events.count, 7)
    }

    @MainActor
    func testLocalPictureCanBeObservedDuringPrerollWithoutImplyingPlayback() async {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let timeline = PlaybackStartupProbe(probes: probes)
        timeline.start(nil)
        timeline.chose(.local)
        timeline.observedLocalPictures(nil)
        timeline.observedLocalPictures(0)
        XCTAssertTrue(input.events.isEmpty)
        input.advance(by: .milliseconds(225))
        timeline.observedLocalPictures(1)
        input.advance(by: .milliseconds(75))
        timeline.milestone(.playerReady)
        timeline.milestone(.admission)
        timeline.observedLocalPictures(2)
        XCTAssertEqual(timeline.readiness.displayMS, 225)
        XCTAssertEqual(timeline.readiness.readyMS, 300)
        XCTAssertNil(timeline.readiness.playingMS)
        timeline.start(nil)
        timeline.chose(.primary)
        timeline.observedLocalPictures(3)
        XCTAssertNil(timeline.readiness.displayMS)
        XCTAssertEqual(input.events.map(\.phase), [.displayedPicture, .playerReady, .admission])
    }

    @MainActor
    func testPendingSeekAndBufferHaveOnlyOneTerminalResultPerOperation() async {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let timeline = PlaybackStartupProbe(probes: probes)
        timeline.start(nil)
        timeline.chose(.local)
        timeline.milestone(.admission)
        timeline.seekingLocal(to: 35, initial: true, now: input.instant)
        timeline.observedLocal(seconds: 1, now: input.instant)
        timeline.seekingLocal(to: 100, now: input.instant)
        input.advance(by: .milliseconds(80))
        timeline.observedLocal(seconds: 99.7, now: input.instant)
        timeline.seekingLocal(to: 8, now: input.instant)
        input.advance(by: .seconds(16))
        timeline.observedLocal(seconds: 40, now: input.instant)
        timeline.waiting(true, playing: false)
        timeline.stop()
        XCTAssertEqual(input.events.map(\.phase), [.admission, .startSeekPositionProxy, .seekPositionProxy,
                                                   .seekPositionProxy, .bufferingProxy])
        XCTAssertEqual(input.events.map(\.outcome), [.completed, .cancelled, .completed, .timedOut, .cancelled])
        XCTAssertEqual(input.events[2].elapsedMS, 80)
    }

    @MainActor
    func testAVSeekCallbacksCannotCompleteSupersedingOrClosedSeeks() async throws {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let timeline = PlaybackStartupProbe(probes: probes)
        timeline.start(nil)
        timeline.chose(.primary)
        timeline.milestone(.admission)
        let first = try XCTUnwrap(timeline.seekingPrimary())
        input.advance(by: .milliseconds(50))
        let second = try XCTUnwrap(timeline.seekingPrimary())
        first(true)
        input.advance(by: .milliseconds(120))
        second(true)
        let last = try XCTUnwrap(timeline.seekingPrimary())
        input.advance(by: .milliseconds(15))
        timeline.stop()
        last(true)
        let seeks = input.events.filter { $0.phase == .seek }
        XCTAssertEqual(seeks.map(\.elapsedMS), [50, 120, 15])
        XCTAssertEqual(seeks.map(\.outcome), [.cancelled, .completed, .cancelled])
        XCTAssertNil(timeline.seekingPrimary())
    }

    @MainActor
    func testUnrecordedAVReadinessCanBeInspectedWithoutBackfillingHistory() async {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant })
        let timeline = PlaybackStartupProbe(probes: probes)
        timeline.start(nil)
        timeline.chose(.primary)
        input.advance(by: .milliseconds(150))
        timeline.milestone(.displayReadyProxy)
        XCTAssertNil(timeline.readiness.playingMS)
        XCTAssertEqual(timeline.readiness.displayMS, 150)
        probes.replace { input.accept($0) }
        timeline.milestone(.playing)
        XCTAssertTrue(input.events.isEmpty)
    }
}
