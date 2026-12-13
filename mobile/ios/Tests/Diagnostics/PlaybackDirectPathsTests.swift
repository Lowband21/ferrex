import Foundation
import XCTest
import FerrexConnectFfi
@testable import FerrexFoundation

final class PlaybackDirectPathsTests: XCTestCase {
    func testExplicitAndTransparentReconnectionAndReuseRemainDistinct() {
        let input = DiagnosticInput()
        let probes = PlaybackDiagnostics(now: { input.instant }, sink: { input.accept($0) })
        let first = PlaybackDirectPaths(probes: probes, reconnecting: false)
        let revision = first.recordingRevision()
        first.observed(revision: revision, usage: .dial, millis: 250, succeeded: true)
        first.observed(revision: revision, usage: .reuse, millis: 0, succeeded: true)
        first.observed(revision: revision, usage: .redial, millis: 985, succeeded: false)
        first.invalidate()
        XCTAssertEqual(first.recordingRevision(), 0)
        first.observed(revision: revision, usage: .reuse, millis: 30, succeeded: true)
        let next = PlaybackDirectPaths(probes: probes, reconnecting: true)
        next.observed(revision: revision, usage: .dial, millis: UInt32.max, succeeded: true)
        for _ in 0..<10_000 { next.observed(revision: revision, usage: .reuse, millis: 3, succeeded: true) }
        XCTAssertEqual(input.events.prefix(4).map(\.phase), [.directConnect, .directReuse, .directReconnect, .directReconnect])
        XCTAssertEqual(input.events.prefix(4).map(\.elapsedMS), [250, 0, 985, 600_000])
        XCTAssertEqual(input.events.prefix(4).map(\.outcome), [.completed, .completed, .failed, .completed])
        XCTAssertEqual(input.events.count, 7)
    }

    func testNewRequestsOnTheSameBridgeSurviveARecordingChangeWithoutLeakingOldWaits() throws {
        let first = DiagnosticInput()
        let second = DiagnosticInput()
        let probes = PlaybackDiagnostics(sink: { first.accept($0) })
        let bridge = PlaybackDirectPaths(probes: probes, reconnecting: false)
        let old = bridge.recordingRevision()
        bridge.observed(revision: old, usage: .dial, millis: 61, succeeded: true)
        probes.replace(with: nil)
        let disabled = bridge.recordingRevision()
        XCTAssertEqual(disabled, 0)
        probes.replace { second.accept($0) }
        let current = bridge.recordingRevision()
        XCTAssertNotEqual(current, old)
        bridge.observed(revision: current, usage: .reuse, millis: 2, succeeded: true)
        bridge.observed(revision: old, usage: .redial, millis: 880, succeeded: false)
        bridge.observed(revision: disabled, usage: .reuse, millis: 39, succeeded: true)
        XCTAssertEqual(first.events.map(\.phase), [.directConnect])
        let event = try XCTUnwrap(second.events.first)
        XCTAssertEqual(second.events.map(\.phase), [.directReuse])
        XCTAssertEqual(event.elapsedMS, 2)
        let bytes = try JSONEncoder().encode(event)
        let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
        XCTAssertEqual(Set(fields.keys), ["phase", "outcome", "elapsedMS"])
    }

    func testAutomaticReconnectAndJoiningWaitShareThePlayerHistoryLimit() throws {
        let recorder = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
        let receive = recorder.playbackReceiver()
        let probes = PlaybackDiagnostics(sink: receive)
        let bridge = PlaybackDirectPaths(probes: probes, reconnecting: false)
        let failure = PlaybackDiagnostic(phase: .playerFailure, outcome: .failed, engine: .primary,
                                         elapsedMS: nil, use: nil, rangeBody: nil, sound: PlaybackSound())
        DispatchQueue.concurrentPerform(iterations: 4_000) { _ in receive(failure) }

        // A request joining an automatic reconnect can wait for part of the
        // same dial. Preserve both intervals without adding them together.
        let revision = bridge.recordingRevision()
        bridge.observed(revision: revision, usage: .redial, millis: 114, succeeded: true)
        bridge.observed(revision: revision, usage: .reuse, millis: 31, succeeded: true)
        recorder.record(.playbackPlaying)
        try XCTUnwrap(probes.begin(.firstRangeBody, engine: .local)).finish(body: .oneMiB)
        let snapshot = recorder.snapshot()
        XCTAssertEqual(snapshot.counts.playback, 3_600)
        XCTAssertEqual(snapshot.counts.playbackErrors, 3_596)
        let log = try XCTUnwrap(snapshot.files().first { $0.0 == "logs/playback-log.txt" }).1
        let lines = String(decoding: log, as: UTF8.self).split(separator: "\n")
        XCTAssertEqual(lines.count, 3_600)
        let tail = Array(lines.suffix(4))
        guard tail.count == 4 else { return XCTFail("Missing the latest playback events") }
        XCTAssertTrue(tail[0].contains("\"directReconnect\"") && tail[0].contains("\"elapsedMS\":114"))
        XCTAssertTrue(tail[1].contains("\"directReuse\"") && tail[1].contains("\"elapsedMS\":31"))
        XCTAssertEqual(tail[2], "info playbackPlaying")
        XCTAssertTrue(tail[3].contains("\"oneMiB\""))
    }
}
