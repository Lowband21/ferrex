import Foundation
import XCTest
import FerrexConnectFfi
import FerrexPresentationCore
@testable import FerrexClient
@testable import FerrexFoundation

/// Use the real playback callback and archive through a session that never
/// opens a network connection or registers for system diagnostic reports.
@MainActor
final class RecordingBoundaryTests: XCTestCase {
    private func withSession(
        _ initial: NativeSessionIdentity,
        owner: FakePlaybackOwner? = nil,
        _ exercise: @MainActor (ClientAppModel, FakeSessionRuntime, NativeDiagnostics, PlaybackDiagnostics) async throws -> Void
    ) async throws {
        let runtime = FakeSessionRuntime(state: .ready(initial))
        let fixture = CorpusDataFixture()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (preferences, suite) = makeSettingsStore()
        defer {
            PlaybackDiagnostics.install(nil)
            try? FileManager.default.removeItem(at: directory)
            UserDefaults.standard.removePersistentDomain(forName: suite)
        }
        let app = ClientAppModel(composition: ClientComposition(
            kind: .live, makeRuntime: { runtime }, clock: HostPresentationClock(),
            shellStore: nil, restoreReader: nil, preferences: preferences,
            makeData: { _ in owner == nil ? ClientData() : fixture.data.makeClientData() },
            makePlayback: { _ in owner },
            makeDiagnostics: { PhoneDiagnostics(temporaryDirectory: directory, sources: .playback) }))
        app.start()
        let source = try XCTUnwrap(app.diagnostics)
        try await exercise(app, runtime, source.log, .shared)
    }

    func testClearRetiresPendingMeasurementsWithoutInterruptingTheSavedStart() async throws {
        let identity = CorpusSession.identity()
        try await withSession(identity) { app, runtime, log, producer in
            let player = PlayerHarness()
            let path = MediaProgressRead.path(PlayerHarness.item)
            player.server.answer(path, corpus: ClientCoreCorpus.mediaProgressInProgress)
            player.server.held = [path]
            defer { player.controller.close(); player.server.release() }
            player.controller.play(PlayerHarness.request())
            try await playerEventually { player.server.waitingCount == 1 }
            let late = log.playbackReceiver()
            let bridge = PlaybackDirectPaths(probes: producer, reconnecting: false)
            let oldWait = bridge.recordingRevision()
            XCTAssertNotEqual(oldWait, 0)
            try XCTUnwrap(producer.begin(.home)).finish()
            await app.account.exportDiagnostics()
            let share = try XCTUnwrap(app.account.diagnosticsExport)
            XCTAssertTrue(FileManager.default.fileExists(atPath: share.url.path))
            app.account.requestClearDiagnostics()
            await app.account.confirmClearDiagnostics()
            player.server.held.removeAll()
            player.server.release()
            try await playerEventually { player.owner.plays.count == 1 }
            XCTAssertEqual(player.owner.plays.first?.startMS, 1_800_000)
            bridge.observed(revision: oldWait, usage: .redial, millis: 100, succeeded: true)
            late(PlaybackDiagnostic(phase: .playerFailure, outcome: .failed, engine: .primary,
                                    elapsedMS: nil, use: nil, rangeBody: nil, sound: nil))
            XCTAssertNil(app.account.diagnosticsExport)
            XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
            XCTAssertEqual(log.snapshot().counts.playback, 0)
            XCTAssertEqual(runtime.state, .ready(identity))

            // Both a fresh Play and the same bridge's next wait are reportable.
            player.controller.close()
            player.controller.play(PlayerHarness.request())
            try await playerEventually { player.owner.plays.count == 2 }
            bridge.observed(revision: bridge.recordingRevision(), usage: .reuse, millis: 3, succeeded: true)
            let snapshot = log.snapshot()
            XCTAssertEqual(snapshot.counts.playback, 3)
            XCTAssertTrue(snapshot.playback.prefix(2).allSatisfy { $0.message.contains("\"use\":\"first\"") })
            await app.account.exportDiagnostics()
            let file = try XCTUnwrap(app.account.diagnosticsExport)
            let archive = try Data(contentsOf: file.url)
            for phase in ["progressLookup", "playRequest", "directReuse"] {
                XCTAssertNotNil(archive.range(of: Data("\"phase\":\"\(phase)\"".utf8)))
            }
            for privateValue in [path, PlayerHarness.item, PlayerHarness.file, "1800000", "In Perpetuity"] {
                XCTAssertNil(archive.range(of: Data(privateValue.utf8)))
            }
            app.account.finishShare(file)
        }
    }

    func testNewLoginOrReducedScopeRetiresTheActivePlayerAndItsRecording() async throws {
        let fixed = CorpusSession.identity()
        func login(_ generation: UUID, scope: NativeSessionScope) -> NativeSessionIdentity {
            NativeSessionIdentity(authority: fixed.authority, access: fixed.access,
                                  deviceID: fixed.deviceID, deviceSessionID: fixed.deviceSessionID,
                                  loginGeneration: generation, scope: scope)
        }
        let next = UUID()
        let renewed = login(next, scope: .full)
        let restricted = login(next, scope: .playback)
        let owner = FakePlaybackOwner()
        try await withSession(login(UUID(), scope: .full), owner: owner) { app, runtime, log, producer in
            let player = try XCTUnwrap(app.player)
            runtime.response = FakeJSONServer.response(ClientCoreCorpus.mediaProgressInProgress)
            let item = ItemKey(kind: .episode, media: PlayerHarness.item,
                               series: LibraryFixtures.id(0x201), library: CorpusSession.shows)
            // Change just the login generation, then just its access scope.
            for (index, identity) in [renewed, restricted].enumerated() {
                await app.shell.settle()
                XCTAssertTrue(app.shell.open(.detail(item: item)))
                var request = PlayerHarness.request()
                request.caller = app.shell.view.caller
                player.play(request)
                try await playerEventually { owner.plays.count == index + 1 }
                owner.phase = .paused
                try await playerEventually { player.status == .paused }
                let pending = try XCTUnwrap(producer.begin(.progressLookup, classifyUse: true))
                await app.account.exportDiagnostics()
                let share = try XCTUnwrap(app.account.diagnosticsExport)
                let archive = try Data(contentsOf: share.url)
                // The app must wire both state transitions and timings to one log.
                XCTAssertNotNil(archive.range(of: Data("info playbackPaused".utf8)))
                XCTAssertNotNil(archive.range(of: Data("\"phase\":\"progressLookup\"".utf8)))
                XCTAssertNotNil(archive.range(of: Data("\"use\":\"first\"".utf8)))
                runtime.publish(.ready(identity))
                pending.finish()
                XCTAssertFalse(player.presented)
                XCTAssertEqual(owner.stops, index + 1)
                XCTAssertNil(app.account.diagnosticsExport)
                XCTAssertFalse(FileManager.default.fileExists(atPath: share.url.path))
                XCTAssertEqual(log.snapshot().counts.playback, 0)
            }
        }
    }

    func testSignOutCancelsAQueuedExportAndRemovesAPreparedShareBeforeTheNetworkReply() async throws {
        try await withSession(SessionFixtures.identity()) { app, runtime, log, producer in
            producer.begin(.home)?.finish()
            XCTAssertEqual(log.snapshot().counts.playback, 1)
            let queued = try XCTUnwrap(app.account.beginExportDiagnostics())
            runtime.publish(.signedOut(server: SessionFixtures.server, reason: .signedOut))
            await queued.value
            XCTAssertNil(app.account.diagnosticsExport)
            XCTAssertEqual(log.snapshot().counts.playback, 0)

            let next = SessionFixtures.identity(epoch: 3)
            runtime.publish(.ready(next))
            try XCTUnwrap(producer.begin(.connection)).finish()
            await app.account.exportDiagnostics()
            let pending = try XCTUnwrap(app.account.diagnosticsExport)
            let inFlight = try XCTUnwrap(producer.begin(.artworkDecode, classifyUse: true))
            XCTAssertTrue(FileManager.default.fileExists(atPath: pending.url.path))
            // The transport hasn't confirmed logout or published a state yet.
            runtime.whileRunning = { [weak app, weak runtime] in
                XCTAssertEqual(runtime?.state, .ready(next))
                XCTAssertNil(app?.account.diagnosticsExport)
                XCTAssertFalse(FileManager.default.fileExists(atPath: pending.url.path))
                inFlight.finish()
                XCTAssertEqual(log.snapshot().counts.playback, 0)
            }
            await app.session.signOut()
            runtime.whileRunning = nil
            XCTAssertTrue(runtime.calls.contains(.logout))
        }
    }
}
