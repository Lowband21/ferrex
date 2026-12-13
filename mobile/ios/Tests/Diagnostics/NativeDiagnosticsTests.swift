import Foundation
import XCTest
import FerrexPresentationCore
@testable import FerrexFoundation

@MainActor
final class NativeDiagnosticsTests: XCTestCase {
    private func recorder() -> NativeDiagnostics {
        NativeDiagnostics(build: .init(version: "0.72.1", build: "360", osMajor: 17))
    }

    func testOnlyClosedEventsReachTheArchiveEvenWithHostileSessionAndBuildData() async throws {
        let secrets = [
            "Bearer secret-value", "password=fixture", "pin=2491", "refresh_token", "auth_cookie",
            "https://user:fixture@10.23.45.67:444/path?tv_code=HKVY5678", "10.23.45.67", "192.168.0.1",
            "[fd12:3456::9]", "router.local", "ferrex://connect/v1/fixture", "ferrex://tv-authorize",
            "Very Private Collection", "/Users/example/Library", "viewer@example.com", "library-only-name",
            "my phone", "sample-device-private-key", "Something Confidential", "ABCDEFGHIJKLMNOP==",
        ]
        let hostile = secrets.joined(separator: "\n")
        let recorder = NativeDiagnostics(build: .init(version: hostile, build: "192.168.0.1", osMajor: 17))
        let device = UUID()
        let session = UUID()
        let generation = UUID()
        let ready = NativeSessionIdentity(
            authority: Authority(account: hostile, server: hostile, epoch: 1, corpusRevision: 8),
            access: AccessSnapshot(accountId: hostile, serverId: hostile, policyRevision: 9, corpusRevision: 8,
                                   permittedLibraryIds: secrets, verifiedAt: hostile, expiresAt: hostile),
            deviceID: device, deviceSessionID: session, loginGeneration: generation)
        recorder.session(.ready(ready))
        recorder.session(.ready(ready))
        recorder.session(.failed(.clockMismatch(server: hostile)))
        recorder.session(.signedOut(server: hostile, reason: .signedOut))
        for value in NativeDiagnosticEvent.allCases {
            recorder.record(value)
        }
        let snapshot = recorder.snapshot()
        XCTAssertEqual(snapshot.app.prefix(3), [.connected, .clockMismatch, .signedOut])
        XCTAssertNil(snapshot.build.version)
        XCTAssertNil(snapshot.build.build)
        XCTAssertNil(NativeDiagnosticBuild(version: "10.23.45.67", build: "bad", osMajor: -1).version)
        let files = try snapshot.files()
        XCTAssertEqual(files.map(\.0), ["manifest.json", "diagnostics.txt", "logs/diagnostic-log.txt", "logs/playback-log.txt"])
        let manifest = try XCTUnwrap(JSONSerialization.jsonObject(with: files[0].1) as? [String: Any])
        XCTAssertEqual(Set(manifest.keys), ["schema", "platform", "release", "events"])
        let archive = try snapshot.archive()
        XCTAssertEqual(archive, try snapshot.archive(), "no per-export IDs or time metadata")
        XCTAssertEqual(Array(archive.prefix(4)), [0x50, 0x4b, 0x03, 0x04])
        for secret in secrets + [device, session, generation].flatMap({ [$0.uuidString, $0.uuidString.lowercased()] }) {
            XCTAssertNil(archive.range(of: Data(secret.utf8)))
            for (_, data) in files { XCTAssertNil(data.range(of: Data(secret.utf8))) }
        }
        for (_, data) in files { XCTAssertNotNil(archive.range(of: data)) }
        let safe = self.recorder()
        safe.session(.ready(ready))
        safe.session(.failed(.clockMismatch(server: hostile)))
        safe.session(.signedOut(server: hostile, reason: .signedOut))
        for event in NativeDiagnosticEvent.allCases { safe.record(event) }
        XCTAssertEqual(safe.snapshot().app, snapshot.app)
        XCTAssertEqual(safe.snapshot().playback, snapshot.playback)
    }

    func testConcurrentCallbacksDoNotLoseEntriesOrPublishAfterClear() async throws {
        let log = recorder()
        await withTaskGroup(of: Void.self) { group in
            for _ in 0..<10 {
                group.addTask {
                    for _ in 0..<40 {
                        log.record(.crashReported)
                        log.record(.playbackBuffering)
                        for _ in 0..<7 { log.record(.playbackPlaying) }
                    }
                    _ = log.snapshot()
                }
            }
        }
        let previous = log.snapshot()
        XCTAssertEqual(previous.counts.app, 400)
        XCTAssertEqual(previous.counts.crashes, 400)
        XCTAssertEqual(previous.counts.playback, 3_200)
        XCTAssertEqual(previous.counts.playbackWarnings, 400)
        let late = log.eventReceiver()
        log.clear()
        await Task.detached { late(.requestInterrupted) }.value
        XCTAssertEqual(log.snapshot().counts.playback, 0)
        XCTAssertEqual(log.snapshot().counts.app, 0)
        XCTAssertEqual(previous.counts.playback, 3_200)
    }

    func testIndependentRingsRemainOrderedAndClearOnlyDiagnostics() async throws {
        let recorder = recorder()
        recorder.record(.crashReported)
        for _ in 0..<499 { recorder.record(.connecting) }
        for _ in 0..<3_600 { recorder.record(.playbackPlaying) }
        recorder.record(.playbackBuffering)
        recorder.record(.playbackFailed)
        XCTAssertEqual(recorder.snapshot().counts.crashes, 1)
        recorder.record(.foreground)
        let snapshot = recorder.snapshot()
        XCTAssertEqual(snapshot.counts.app, 500)
        XCTAssertEqual(snapshot.counts.playback, 3_600)
        XCTAssertEqual(snapshot.counts.crashes, 0)
        XCTAssertEqual(snapshot.counts.playbackWarnings, 1)
        XCTAssertEqual(snapshot.counts.playbackErrors, 1)
        XCTAssertEqual(snapshot.app.last, .foreground)
        XCTAssertEqual(snapshot.playback.suffix(2), [.transition(.playbackBuffering), .transition(.playbackFailed)])
        XCTAssertLessThan(try snapshot.archive().count, 200_000)
        recorder.clear()
        XCTAssertEqual(recorder.snapshot().counts.app, 0)
        XCTAssertEqual(recorder.snapshot().counts.playback, 0)
        XCTAssertEqual(NativeDiagnosticEvent.response(status: 429), .requestLimited)
        XCTAssertEqual(NativeDiagnosticEvent.response(status: 403), .requestRefused)
        XCTAssertEqual(NativeDiagnosticEvent.response(status: 503), .requestFailed)
        XCTAssertNil(NativeDiagnosticEvent.response(status: 200))
        XCTAssertNil(NativeDiagnosticEvent.response(status: 9_999))
    }

    func testPruningAndExportRefuseARedirectedTemporaryDirectory() async throws {
        let manager = FileManager.default
        let base = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? manager.removeItem(at: base) }
        let unrelated = base.appendingPathComponent("unrelated")
        let sentinel = unrelated.appendingPathComponent(UUID().uuidString)
        try manager.createDirectory(at: sentinel, withIntermediateDirectories: true)
        try manager.createSymbolicLink(at: base.appendingPathComponent("FerrexDiagnostics-v1"),
                                       withDestinationURL: unrelated)
        let exports = NativeDiagnosticExports(temporaryDirectory: base)
        XCTAssertThrowsError(try exports.clear())
        do {
            _ = try await exports.prepare(recorder().snapshot())
            XCTFail("A redirected directory must never receive an export")
        } catch {}
        XCTAssertEqual(try manager.contentsOfDirectory(atPath: unrelated.path), [sentinel.lastPathComponent])
    }

    func testExpiryRetiresOnlyTheActiveShareAndNotifiesThePresenter() async throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: base) }
        let exports = NativeDiagnosticExports(temporaryDirectory: base, lifetime: .milliseconds(30))
        var expired: [URL] = []
        exports.onExpiry = { file in
            XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
            expired.append(file)
        }
        let snapshot = recorder().snapshot()
        let first = try await exports.prepare(snapshot)
        exports.discard(first)
        let active = try await exports.prepare(snapshot)
        for _ in 0..<100 where expired.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(expired, [active])
        XCTAssertFalse(FileManager.default.fileExists(atPath: active.path))
    }

    func testShareLifetimeSupersessionColdCleanupAndCancellation() async throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: base) }
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
        let sentinel = base.appendingPathComponent("independent-library")
        try Data("unrelated".utf8).write(to: sentinel)
        let exports = NativeDiagnosticExports(temporaryDirectory: base)
        let recorder = recorder()
        recorder.record(.playbackBuffering)
        let snapshot = recorder.snapshot()
        let first = try await exports.prepare(snapshot)
        XCTAssertEqual(first.lastPathComponent, "ferrex-diagnostics.zip")
        XCTAssertEqual(try Data(contentsOf: first), try snapshot.archive())
        let second = try await exports.prepare(snapshot)
        XCTAssertNotEqual(first, second)
        XCTAssertFalse(FileManager.default.fileExists(atPath: first.path))
        exports.discard(first)
        exports.discard(sentinel)
        XCTAssertTrue(FileManager.default.fileExists(atPath: second.path))
        exports.discard(second)
        XCTAssertFalse(FileManager.default.fileExists(atPath: second.path))
        let abandoned = try await exports.prepare(snapshot)
        let relaunched = NativeDiagnosticExports(temporaryDirectory: base)
        XCTAssertFalse(FileManager.default.fileExists(atPath: abandoned.path))
        let cancelled = Task { try await relaunched.prepare(snapshot) }
        cancelled.cancel()
        do { _ = try await cancelled.value; XCTFail("cancelled export opened") } catch is CancellationError {}
        let final = try await relaunched.prepare(snapshot)
        try relaunched.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: final.path))
        XCTAssertEqual(try Data(contentsOf: sentinel), Data("unrelated".utf8))
    }
}
