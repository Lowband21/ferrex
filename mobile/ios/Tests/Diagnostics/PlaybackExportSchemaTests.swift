import Foundation
import XCTest
@testable import FerrexFoundation

final class PlaybackExportSchemaTests: XCTestCase {
    func testRecorderRetiresSpansPathRevisionsAndQueuedCallbacksOnClear() throws {
        let recorder = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
        let oldReceiver = recorder.playbackReceiver()
        let probe = PlaybackDiagnostics(sink: oldReceiver)
        let revision = probe.recordingRevision
        XCTAssertNotEqual(revision, 0)
        let stale = try XCTUnwrap(probe.begin(.ticket))
        probe.path(.directConnect, milliseconds: 5, succeeded: true, revision: revision)
        XCTAssertEqual(recorder.snapshot().counts.playback, 1)

        recorder.clear()
        probe.replace(with: recorder.playbackReceiver())
        stale.finish()
        probe.path(.directReuse, milliseconds: 12, succeeded: true, revision: revision)
        oldReceiver(PlaybackDiagnostic(phase: .home, outcome: .completed, engine: nil,
                                       elapsedMS: 12, use: nil, rangeBody: nil, sound: nil))
        XCTAssertTrue(recorder.snapshot().playback.isEmpty)

        try XCTUnwrap(probe.begin(.playerReady)).finish()
        probe.path(.directReconnect, milliseconds: 7, succeeded: true, revision: probe.recordingRevision)
        let rows = recorder.snapshot().playback.map(\.message)
        XCTAssertEqual(rows.count, 2)
        XCTAssertTrue(rows.first?.contains("playerReady") == true)
        XCTAssertTrue(rows.last?.contains("directReconnect") == true)
    }

    func testEveryProducerPhaseHasAnApprovedExportRepresentation() throws {
        for phase in PlaybackDiagnostic.Phase.allCases {
            let event = PlaybackDiagnostic(phase: phase, outcome: .completed, engine: .primary,
                                           elapsedMS: 42, use: .first,
                                           rangeBody: phase == .firstRangeBody ? .through64KiB : nil,
                                           sound: phase == .sound ? PlaybackSound() : nil)
            let measurement = try XCTUnwrap(NativePlaybackMeasurement(event), phase.rawValue)
            let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: measurement.compact) as? [String: Any])
            XCTAssertEqual(fields["phase"] as? String, phase.rawValue)
        }
    }

    func testAllowsBoundedPlaybackFactsAndRejectsNewPersonalFields() throws {
        let range: [String: Any] = [
            "phase": "firstRangeBody", "outcome": "completed", "engine": "local", "use": "first",
            "elapsedMS": 400, "rangeBody": "oneMiB",
        ]
        let sound: [String: Any] = [
            "session": "activationFailed", "tracks": "playable", "selection": "selected", "recovery": "none",
            "decoded": "unknown", "playedBuffers": "unknown", "outputPresent": true, "muted": false,
            "playerVolumeZero": false, "outputVolumeZero": false, "itemTrackEnabled": true,
        ]
        let failure: [String: Any] = ["phase": "sound", "engine": "primary", "outcome": "failed", "sound": sound]
        func check(_ facts: [String: Any]) throws -> NativeDiagnosticEvent.Level? {
            let data = try JSONSerialization.data(withJSONObject: facts, options: [.sortedKeys])
            return NativePlaybackMeasurement.checked(data)?.level
        }

        XCTAssertEqual(try check(range), .info)
        XCTAssertEqual(try check(failure), .error)
        XCTAssertEqual(try check(["phase": "playerReady", "outcome": "timedOut", "elapsedMS": 600_000]), .warning)
        for key in ["engine", "phase", "use", "outcome", "rangeBody", "server", "account", "file"] {
            var rejected = range
            rejected[key] = "Someone's library"
            XCTAssertNil(try check(rejected))
        }
        for value in [-1, 600_001] {
            var rejected = range
            rejected["elapsedMS"] = value
            XCTAssertNil(try check(rejected))
        }
        for key in ["outputLabel", "tracks", "session", "outputPresent", "outputVolumeZero", "itemTrackEnabled"] {
            var device = sound
            device[key] = "Personal headphones"
            var rejected = failure
            rejected["sound"] = device
            XCTAssertNil(try check(rejected))
        }
        XCTAssertNil(NativePlaybackMeasurement.checked(Data(repeating: 0x20, count: 513)))
    }
}
