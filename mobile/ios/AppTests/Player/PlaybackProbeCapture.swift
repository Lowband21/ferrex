import Foundation
import XCTest
@testable import FerrexFoundation

/// Exercise the app's actual export boundary with the events emitted by the
/// live Home, library, artwork and progress code. Keep the typed observations
/// in the test process only so callers can assert timing and cancellation.
final class PlaybackProbeCapture: @unchecked Sendable {
    private let lock = NSLock()
    private let recorder = NativeDiagnostics(build: .init(version: nil, build: nil, osMajor: 17))
    private var observations: [PlaybackDiagnostic] = []

    var events: [PlaybackDiagnostic] { lock.withLock { observations } }

    func start() {
        let receive = recorder.playbackReceiver()
        PlaybackDiagnostics.install { [weak self] value in
            guard let self else { return }
            self.lock.withLock {
                receive(value)
                self.observations.append(value)
            }
        }
    }

    func stop(file: StaticString = #filePath, line: UInt = #line) {
        PlaybackDiagnostics.install(nil)
        let (expected, snapshot) = lock.withLock { (observations, recorder.snapshot()) }
        do {
            let log = try XCTUnwrap(snapshot.files().first { $0.0 == "logs/playback-log.txt" }, file: file, line: line)
            let lines = String(decoding: log.1, as: UTF8.self).split(separator: "\n")
            XCTAssertEqual(lines.count, expected.count, "Dropped or duplicated measurements", file: file, line: line)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys]
            for (event, row) in zip(expected, lines) {
                let json = String(decoding: try encoder.encode(event), as: UTF8.self)
                XCTAssertTrue(row.hasSuffix(" measurement " + json), "Missing or reordered \(event.phase) measurement",
                              file: file, line: line)
            }
        } catch {
            XCTFail("Unable to check the playback log", file: file, line: line)
        }
    }
}
