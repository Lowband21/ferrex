#if os(iOS)
import AVFoundation
import Foundation
import XCTest
@testable import FerrexFoundation

@MainActor
final class NativeWatchWritesTests: XCTestCase {
    private let media = WatchFixture.movie

    private func started(_ fixture: HintConnection, journal: JournalStore) throws -> NativeAuthorityOwner {
        let owner = NativeAuthorityOwner(store: fixture.store,
            cacheDirectory: FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString),
            player: AVPlayer(), connection: fixture, platformEvents: false, journalDirectory: journal.directory)
        try owner.start()
        return owner
    }

    private func signIn(_ owner: NativeAuthorityOwner, as user: String = "alice",
                        server: String = "https://one.example") async throws -> NativeSessionIdentity {
        try await owner.connect(input: server)
        try await owner.login(username: user, password: "fixture")
        for _ in 0..<250 {
            if let identity = owner.session.state.identity, owner.canBrowse { return identity }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw NativeRequestError.notReady
    }

    func testReviewedMarkAndClearAreDurableAndNeverMutateThroughAStaleTarget() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try started(fixture, journal: journal)
        defer { owner.stop() }
        let identity = try await signIn(owner)
        let scope = try WriteScope(identity)
        let media = self.media
        let saved = NativeSavedProgress(position: 33, duration: 100, completed: false)
        var marked = false
        var changes: [String] = []
        fixture.journalAnswer = { path, method, body in
            switch (method, path) {
            case ("POST", "api/v1/watch/global/query"):
                let item = GlobalWatchItem(media_id: media, canonical_media_key: WatchFixture.key(media),
                                           is_watched: marked, completion_count: marked ? 1 : 0,
                                           revision: marked ? 5 : 4, last_completed_at: nil)
                let row = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item))
                return try WatchFixture.json(["status": "success", "data": [
                    "version": 2, "items": [row], "watch_revision": 30
                ]])
            case ("POST", "api/v1/watch/commands"):
                let pending = try XCTUnwrap(journal.pending(ManualWatch.name, in: scope).first)
                let id = pending.operation.id.journalID
                let command = try XCTUnwrap(try JSONSerialization.jsonObject(with: XCTUnwrap(body)) as? [String: Any])
                XCTAssertEqual(command["command_id"] as? String, id)
                let change = try XCTUnwrap(command["command"] as? [String: Any])
                XCTAssertEqual(change["expected_revision"] as? Int, 4)
                XCTAssertEqual(change["kind"] as? String, "mark_watched")
                changes.append(id)
                marked = true
                let item = GlobalWatchItem(media_id: media, canonical_media_key: WatchFixture.key(media),
                                           is_watched: true, completion_count: 1, revision: 5, last_completed_at: nil)
                let row = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item))
                return try WatchFixture.json(["status": "success", "data": [
                    "command_id": id, "action_id": UUID().journalID, "items": [row], "committed": true,
                    "count_delta": 1, "ordinary_watch_revision": 31
                ]])
            case ("GET", "api/v1/media/\(media.logical.journalID)/progress"):
                return try WatchFixture.json(["status": "success", "data": ["media_id": media.logical.journalID,
                    "position": 33, "duration": 100, "percentage": 33, "is_completed": false]])
            case ("DELETE", "api/v1/watch/progress/\(media.logical.journalID)"):
                let pending = try XCTUnwrap(journal.pending(ClearProgress.name, in: scope).first)
                XCTAssertNotNil(pending.checkpoint)
                changes.append("clear")
                return NativeResponse(status: 204)
            default: return nil
            }
        }
        let previousLogin = NativeSessionIdentity(authority: identity.authority, access: identity.access,
                                                  deviceID: identity.deviceID, deviceSessionID: UUID())
        do {
            _ = try await owner.watchTarget(media, progress: saved, for: previousLogin)
            XCTFail("The same account's earlier login could create a fresh action")
        } catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        let target = try await owner.watchTarget(media, progress: saved, for: identity)
        XCTAssertEqual(target.isWatched, false)
        let mark = try await owner.enqueueWatch(.markWatched, on: target, for: identity)
        XCTAssertEqual(mark, .committed)
        let duplicate = try await owner.enqueueWatch(.markWatched, on: target, for: identity)
        XCTAssertEqual(duplicate, .committed)
        XCTAssertEqual(changes.count, 1)
        let updated = try await owner.watchTarget(media, progress: saved, for: identity)
        XCTAssertEqual(updated.isWatched, true)
        XCTAssertTrue(updated.hasProgress)
        let clear = try await owner.enqueueWatch(.clearProgress, on: updated, for: identity)
        XCTAssertEqual(clear, .committed)
        XCTAssertEqual(changes.count, 2)
        XCTAssertEqual(changes.last, "clear")
        XCTAssertEqual(owner.session.watchRevision, 2)
        let bob = try await signIn(owner, as: "bob")
        do {
            _ = try await owner.enqueueWatch(.markUnwatched, on: updated, for: bob)
            XCTFail("A target captured for Alice was accepted under Bob")
        } catch { XCTAssertEqual(error as? NativeRequestError, .stale) }
        XCTAssertEqual(changes.count, 2)
        XCTAssertTrue(try journal.pending(ManualWatch.name, in: WriteScope(bob)).isEmpty)
    }

    func testLostMarkRemainsVisibleWithoutSendingToAnotherCanonicalTitle() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try started(fixture, journal: journal)
        defer { owner.stop() }
        let identity = try await signIn(owner)
        let scope = try WriteScope(identity)
        let media = self.media
        var commands = [Data]()
        fixture.journalAnswer = { path, _, body in
            switch path {
            case "api/v1/watch/global/query":
                // The first command loses its reply, then the same logical
                // item is associated with another title at the same revision.
                let key = WatchKey(kind: "movie", provider: "tmdb", movie_id: commands.isEmpty ? 501 : 502,
                                   series_id: nil, season_number: nil, episode_number: nil)
                let item = GlobalWatchItem(media_id: media, canonical_media_key: key, is_watched: false,
                                           completion_count: 0, revision: 4, last_completed_at: nil)
                let row = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item))
                return try WatchFixture.json(["status": "success", "data": [
                    "version": 2, "items": [row], "watch_revision": 30
                ]])
            case "api/v1/watch/commands":
                commands.append(try XCTUnwrap(body))
                return NativeResponse(status: 503)
            default: return nil
            }
        }
        let target = try await owner.watchTarget(media, progress: nil, for: identity)
        let first = try await owner.enqueueWatch(.markWatched, on: target, for: identity)
        XCTAssertEqual(first, .pending)
        let saved = try XCTUnwrap(journal.pending(ManualWatch.name, in: scope).first)
        for _ in 0..<300 {
            if try journal.record(saved.operation.id, in: scope)?.status == .unresolved { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        await owner.progressWritten()
        XCTAssertEqual(owner.session.watchRevision, 2, "The first retry and the changed identity must refresh the page")
        let latest = try await owner.watchTarget(media, progress: nil, for: identity)
        XCTAssertTrue(latest.pending)
        XCTAssertTrue(latest.needsReview)
        let retry = try await owner.enqueueWatch(.retry, on: latest, for: identity)
        XCTAssertEqual(retry, .pending)
        XCTAssertEqual(commands.count, 1)
        XCTAssertEqual(try journal.pending(ManualWatch.name, in: scope).map(\.operation), [saved.operation])
    }

    func testTokenRotationDuringClearOnlyReadsBackAndNeverRepeatsTheDelete() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let owner = try started(fixture, journal: journal)
        defer { owner.stop() }
        let identity = try await signIn(owner)
        let scope = try WriteScope(identity)
        let media = self.media
        var sends = [String]()
        fixture.journalAnswer = { path, method, _ in
            switch (method, path) {
            case ("POST", "api/v1/watch/global/query"):
                return NativeResponse(status: 404)
            case ("GET", "api/v1/media/\(media.logical.journalID)/progress"):
                sends.append(method)
                return try WatchFixture.json(["status": "success", "data": ["media_id": media.logical.journalID,
                    "position": 33, "duration": 100, "percentage": 33, "is_completed": false]])
            case ("DELETE", "api/v1/watch/progress/\(media.logical.journalID)"):
                sends.append(method)
                return NativeResponse(status: 401)
            default: return nil
            }
        }
        let saved = NativeSavedProgress(position: 33, duration: 100, completed: false)
        let target = try await owner.watchTarget(media, progress: saved, for: identity)
        let result = try await owner.enqueueWatch(.clearProgress, on: target, for: identity)
        XCTAssertEqual(result, .pending)
        for _ in 0..<250 {
            if owner.session.state.identity != nil, owner.session.writeIssue == .conflict { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertEqual(fixture.api.refreshCount, 1)
        XCTAssertEqual(sends, ["GET", "DELETE", "GET"])
        let row = try XCTUnwrap(journal.latest(media.stream, among: [ClearProgress.name], in: scope))
        XCTAssertEqual(row.status, .conflict)
        XCTAssertEqual(owner.session.writeIssue, .conflict)
    }

    func testOfflineManualActionIsIsolatedAcrossRelaunchAccountServerAndPolicyChange() async throws {
        let journal = JournalFixture.store(self)
        let fixture = HintConnection()
        let first = try started(fixture, journal: journal)
        let identity = try await signIn(first)
        let scope = try WriteScope(identity)
        let media = self.media
        var sent = [Data]()
        fixture.journalAnswer = { path, _, body in
            if path == "api/v1/watch/global/query" {
                let item = GlobalWatchItem(media_id: media, canonical_media_key: WatchFixture.key(media),
                                           is_watched: true, completion_count: 1, revision: 8, last_completed_at: nil)
                let row = try JSONSerialization.jsonObject(with: JSONEncoder().encode(item))
                return try WatchFixture.json(["status": "success", "data": [
                    "version": 2, "items": [row], "watch_revision": 98
                ]])
            }
            guard path == "api/v1/watch/commands" else { return nil }
            sent.append(try XCTUnwrap(body))
            return try WatchFixture.json(["error": ["status": 409, "delivery": "rejected",
                                                    "code": "watch_revision_changed"]], status: 409)
        }
        let target = try await first.watchTarget(media, progress: nil, for: identity)
        first.writes.pump.pause()
        let initial = try await first.enqueueWatch(.markUnwatched, on: target, for: identity)
        XCTAssertEqual(initial, .pending)
        let pending = try XCTUnwrap(journal.pending(ManualWatch.name, in: scope).first)
        // Do not leave an automatic sign-in candidate for Alice. A launch
        // that actually re-verifies her original grant may legitimately send.
        try await first.logout()
        first.stop()
        XCTAssertTrue(sent.isEmpty)
        let next = try started(fixture, journal: journal)
        defer { next.stop() }
        for (user, origin, policy) in [("bob", "https://one.example", 1), ("alice", "https://two.example", 1),
                                       ("alice", "https://one.example", 2)] {
            fixture.api.policyRevision = policy
            let other = try await signIn(next, as: user, server: origin)
            await next.progressWritten()
            XCTAssertNotEqual(try WriteScope(other), scope)
            XCTAssertTrue(sent.isEmpty)
            XCTAssertEqual(try journal.record(pending.operation.id, in: scope), pending)
            try await next.logout()
        }
        fixture.api.policyRevision = 1
        fixture.api.corpusRevision = 9
        let restored = try await signIn(next)
        await next.progressWritten()
        XCTAssertEqual(try WriteScope(restored), scope)
        XCTAssertEqual(sent.count, 1)
        let body = try XCTUnwrap(try JSONSerialization.jsonObject(with: XCTUnwrap(sent.first)) as? [String: Any])
        XCTAssertEqual(body["command_id"] as? String, pending.operation.id.journalID)
        XCTAssertEqual(try journal.record(pending.operation.id, in: scope)?.status, .conflict)
        let refreshed = try await next.watchTarget(media, progress: nil, for: restored)
        XCTAssertTrue(refreshed.needsReview)
        XCTAssertFalse(refreshed.pending)
    }
}
#endif
