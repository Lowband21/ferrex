import AVFoundation
import Observation
import UIKit
import SwiftUI
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
import XCTest
@testable import FerrexClient

/// The server and system audio activation are controlled. The product browser,
/// request handles, player, range loader, seek and position writer run together.
@MainActor
final class CatalogFlowTests: XCTestCase {
    func testUndoAndSleepKeepDuplicateOccurrencesSeparate() {
        let library = UUID().uuidString.lowercased()
        func song() -> CatalogTitle {
            CatalogTitle(target: CatalogTarget(library: library, item: UUID().uuidString.lowercased()),
                         kind: "music.recording", title: "Track", revision: 1, available: true,
                         coverPath: nil, byline: nil, gapFrom: nil)
        }
        let first = song()
        let queue = CatalogLineupHandle()
        XCTAssertTrue(queue.insert(titles: [first, first], next: false))
        XCTAssertTrue(queue.enqueue(titles: [song(), first], next: true))
        XCTAssertTrue(queue.window(start: 0, limit: 4).canUndo)
        XCTAssertTrue(queue.undo())
        XCTAssertEqual(queue.window(start: 0, limit: 4).rows.map(\.number), [1, 2])
        XCTAssertTrue(queue.setSleep(minutes: 0))
        XCTAssertEqual(queue.window(start: 0, limit: 0).sleepMinutes, 0)
        XCTAssertNil(queue.upcoming())
        XCTAssertFalse(queue.commitUpcoming(current: 1, next: 2))
        XCTAssertTrue(queue.setSleep(minutes: nil))
        XCTAssertTrue(queue.commitUpcoming(current: 1, next: 2))
        XCTAssertFalse(queue.takeSleepPause())
    }

    func testFileSubtitleIdentifiersAndFlags() throws {
        let token = String(repeating: "a", count: 64)
        let row: [String: Any] = ["id": token, "format": "ass", "title": "Signs", "language": "eng",
                                  "forced": true, "hearing_impaired": true]
        func decode(_ rows: [[String: Any]]) throws -> [CatalogTextFile] {
            try CatalogTextFile.decode(JSONSerialization.data(withJSONObject: rows))
        }
        let track = try XCTUnwrap(decode([row]).first)
        XCTAssertTrue(track.name.contains("Forced") && track.name.contains("SDH"))
        XCTAssertEqual(track.language, "eng")
        XCTAssertThrowsError(try decode([row, row]))
        XCTAssertThrowsError(try decode([["id": "other/words", "format": "ass"]]))
        XCTAssertThrowsError(try decode([["id": token, "format": "../vtt"]]))
    }

    @MainActor
    private final class Server: CatalogMediaOwner {
        let library = LibraryFixtures.id(3)
        let clip = LibraryFixtures.id(4)
        private let edition = LibraryFixtures.id(5)
        private let variant = LibraryFixtures.id(6)
        private let part = LibraryFixtures.id(7)
        private let lease = LibraryFixtures.id(9)
        private let base = "api/v1/catalog/"
        private let scope: [String: Any] = [
            "account_id": CorpusSession.account, "server_id": CorpusSession.server,
            "policy_revision": 7, "corpus_revision": 11
        ]
        let movie: Data
        let hold = FakeJSONServer()
        var exists = false
        var owner = true
        var enabled = true
        var mixedDirectory = false
        var family = "personal_videos"
        var pages = 0
        var paginated = false
        var shared = false
        var allowed = true
        var audioAllowed = true
        var version = "1"
        var ranges = 0
        let second = LibraryFixtures.id(14)
        private(set) var queueSlots = [Int]()
        private(set) var playedParts = Set<String>()
        private(set) var completedTracks = [String]()
        private var revisions = [String: Int]()
        var coverRevision = 3
        private func jpeg() throws -> Data {
            let size = CGSize(width: coverRevision == 3 ? 48 : 56, height: 64)
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let image = UIGraphicsImageRenderer(size: size, format: format).image { context in
                (coverRevision == 3 ? UIColor.purple : UIColor.green).setFill()
                context.fill(CGRect(origin: .zero, size: size))
            }
            return try XCTUnwrap(image.jpegData(compressionQuality: 0.9))
        }
        var revision = 0
        var bookmark: Any?
        var lost: Data?
        var retried = false
        weak var media: NativeMediaSession?
        weak var live: LiveClientData?

        init(movie: Data) { self.movie = movie }

        func bindCatalogMedia(_ proposed: NativeMediaSession, for identity: NativeSessionIdentity,
                              until deadline: UInt64, video: Bool, localDecoder: Bool) throws {
            XCTAssertEqual(video, family != "music")
            XCTAssertEqual(identity.access.permittedLibraryIds, [library])
            media = proposed
            proposed.authorize(title: "Personal video", validUntilContinuousUS: deadline,
                               observationSource: localDecoder ? .localDecoder : .avPlayer)
        }

        func activateCatalogAudio(_ current: NativeMediaSession) -> Bool { media === current && audioAllowed }

        func endCatalogMedia(_ current: NativeMediaSession) {
            XCTAssertTrue(media === current)
            media = nil
            current.stop()
        }

        private func json(_ value: [String: Any]) throws -> NativeResponse {
            let answer: [String: Any] = ["status": "success", "data": [
                "version": version, "scope": scope, "value": value
            ]]
            return NativeResponse(status: 200, headers: ["x-ferrex-catalog-version": version],
                                  body: try JSONSerialization.data(withJSONObject: answer))
        }

        private func object(_ data: Data) throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        }

        func send(_ request: NativeRequest) async throws -> NativeResponse {
            if request.path == "api/v1/users/me/permissions" {
                var root = try object(ClientCoreCorpus.accountPermissions.body)
                var body = try XCTUnwrap(root["data"] as? [String: Any])
                body["permissions"] = ["libraries:read": true, "libraries:create": true, "libraries:scan": true]
                root["data"] = body
                return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root))
            }
            if request.path == "api/v1/libraries" {
                let empty = Data(#"{"status":"success","data":[]}"#.utf8)
                return NativeResponse(status: 200, body: mixedDirectory ? ClientCoreCorpus.adminLibraries.body : empty)
            }
            XCTAssertEqual(request.headers["x-ferrex-catalog-version"], "1")
            if family == "music", request.path != base + "libraries" {
                return try recording(request)
            }
            let target = ["library": library, "item": clip]
            let folder: [String: Any] = ["id": library, "family": family, "name": "Journeys",
                                         "enabled": true, "private": family == "personal_videos"]
            let summary: [String: Any] = ["target": target, "kind": "personal.video",
                                          "title": "Lake", "revision": coverRevision, "available": true, "cover_revision": coverRevision]
            switch request.path {
            case base + "libraries":
                guard enabled else { return NativeResponse(status: 404, body: Data()) }
                let ids = exists ? [library] : []
                var access = scope
                access["permitted_library_ids"] = ids
                access["verified_at"] = "2026-01-01T00:00:00Z"
                access["expires_at"] = "2026-01-02T00:00:00Z"
                let personal = family == "personal_videos"
                let controls: [String: Any] = [
                    "create": personal && owner, "scan": owner, "resume_queue": family == "music", "owned": personal && owner ? ids : [],
                    "presets": !personal && owner ? [family] : []
                ]
                return try json(["access": access, "controls": controls, "libraries": exists ? [folder] : []])
            case base + "manage":
                guard case .json(let bytes) = request.body else { throw NativeRequestError.undecodable }
                let action = try XCTUnwrap(object(bytes)["action"] as? [String: Any])
                let other = LibraryFixtures.id(10)
                switch action["action"] as? String {
                case "folders":
                    return try json(["result": "folders", "parent": "", "more": false,
                                     "entries": [["name": "Trips", "selectable": true]]])
                case "create":
                    XCTAssertTrue(request.evidence.contains(.accessMutation))
                    XCTAssertFalse(request.replayAfterRefresh)
                    XCTAssertEqual(action["roots"] as? [String], ["Trips"])
                    XCTAssertEqual(action["name"] as? String, "Journeys")
                    exists = true
                    return try json(["result": "created", "library": folder])
                case "scan":
                    return try json(["result": "scanned", "library": library, "report": [
                        "published": 1, "inspected": 1, "unchanged": 0, "quarantined": 0,
                        "warnings": 0, "unavailable": 0
                    ]])
                case "people":
                    let person: [String: Any] = ["account_id": other, "username": "viewer",
                        "revision": shared ? 4 : 3, "shared": shared, "eligible": true]
                    return try json(["result": "people", "library": library, "more": false, "entries": [person]])
                case "share":
                    XCTAssertEqual(action["revision"] as? Int, shared ? 4 : 3)
                    shared = try XCTUnwrap(action["shared"] as? Bool)
                    return try json(["result": "shared", "library": library, "account_id": other, "shared": shared])
                default: throw NativeRequestError.invalidPath
                }
            case base + "page":
                pages += 1
                if paginated, case .json(let bytes) = request.body,
                   try object(bytes)["cursor"] as? [String: Any] == nil {
                    let first = LibraryFixtures.id(12)
                    var entry = summary
                    entry["target"] = ["library": library, "item": first]
                    entry["title"] = "Beach"
                    let cursor: [String: Any] = ["library": library, "revision": coverRevision, "after": first]
                    return try json(["library": library, "revision": coverRevision, "entries": [entry], "next": cursor])
                }
                return try json(["library": library, "revision": coverRevision, "entries": [summary]])
            case base + "changes":
                let change: [String: Any] = ["target": target, "revision": coverRevision, "removed": false]
                return try json(["library": library, "head": coverRevision, "through": coverRevision,
                                 "reset": false, "entries": [change]])
            case base + "\(library)/\(clip)/artwork/cover/\(coverRevision)":
                return NativeResponse(status: 200,
                    headers: ["x-ferrex-catalog-version": version, "Content-Type": "image/jpeg"], body: try jpeg())
            case base + "detail":
                if hold.held.contains(request.path) { _ = try await hold.send(request) }
                let choice: [String: Any] = ["edition": edition, "rendition": variant, "content": "video", "available": true, "whole_file": true]
                return try json(["summary": summary, "renditions": [choice], "orderings": [],
                                 "artwork": [["slot": "cover", "width": coverRevision == 3 ? 48 : 56, "height": 64,
                                              "revision": coverRevision]], "credits": [], "more_credits": false])
            case base + "open":
                let piece: [String: Any] = ["id": part, "asset": LibraryFixtures.id(8), "asset_revision": 1,
                                            "extent": ["kind": "whole"], "duration_ms": 6000]
                let manifest: [String: Any] = ["target": target, "kind": "personal.video", "edition": edition,
                    "rendition": variant, "content": "video", "revision": 1, "parts": [piece]]
                var plan: [String: Any] = ["manifest": manifest, "presentation": "video", "delivery": "catalog_resource",
                                           "lease": ["id": lease, "expires_at": "2099-01-01T00:00:00Z"]]
                if let bookmark { plan["position"] = ["revision": revision, "bookmark": bookmark] }
                return try json(plan)
            case base + "position":
                guard case .json(let bytes) = request.body else { throw NativeRequestError.undecodable }
                let command = try XCTUnwrap(object(bytes)["command"] as? [String: Any])
                let operation = try XCTUnwrap(command["operation_id"] as? String)
                if let lost, !retried {
                    XCTAssertEqual(lost, bytes)
                    retried = true
                } else {
                    XCTAssertEqual(command["expected_revision"] as? Int, revision)
                    revision += 1
                    bookmark = command["bookmark"]
                    if lost == nil {
                        lost = bytes
                        return NativeResponse(status: 503)
                    }
                }
                return try json(["operation_id": operation, "revision": revision])
            case base + [library, clip, edition, variant, part, "1", "1"].joined(separator: "/"):
                guard allowed else { return NativeResponse(status: 403) }
                XCTAssertEqual(request.headers["x-ferrex-catalog-lease"], lease)
                let range = try XCTUnwrap(request.headers["Range"])
                XCTAssertTrue(range.hasPrefix("bytes="))
                let numbers = range.dropFirst(6).split(separator: "-").compactMap { Int($0) }
                guard numbers.count == 2, numbers[0] >= 0, numbers[1] >= numbers[0],
                      numbers[1] < movie.count else { throw NativeRequestError.invalidPath }
                let bytes = movie.subdata(in: numbers[0]..<(numbers[1] + 1))
                XCTAssertEqual(request.maximumResponseBytes, bytes.count)
                ranges += 1
                return NativeResponse(status: 206, headers: [
                    "Content-Type": "video/mp4", "x-ferrex-catalog-version": "1",
                    "Content-Range": "bytes \(numbers[0])-\(numbers[1])/\(movie.count)"
                ], body: bytes)
            default: throw NativeRequestError.invalidPath
            }
        }

        // Two separate recordings served through the normal catalog
        // ranges. A prepared lease can read but cannot report a listen.
        private func recording(_ request: NativeRequest) throws -> NativeResponse {
            func row(_ key: String) -> [String: Any] {
                ["target": ["library": library, "item": key], "kind": "music.recording",
                 "title": key == clip ? "First" : "Second", "revision": 1, "available": true]
            }
            func body() throws -> [String: Any] {
                guard case .json(let value) = request.body else { throw NativeRequestError.undecodable }
                return try object(value)
            }
            func item(_ reference: [String: Any]) throws -> String {
                let key = try XCTUnwrap(reference["item"] as? String)
                XCTAssertEqual(reference["library"] as? String, library)
                XCTAssertTrue([clip, second].contains(key))
                return key
            }
            switch request.path {
            case base + "page":
                return try json(["library": library, "revision": 1, "entries": [row(clip), row(second)]])
            case base + "detail":
                let key = try item(body())
                let music: [String: Any] = ["artists": ["Fixture"], "sample_rate": 48_000, "channels": 2,
                                            "bits_per_sample": 16, "codec": "pcm_s16le", "duration_ms": 4_000]
                let choice: [String: Any] = ["edition": key == clip ? edition : LibraryFixtures.id(15),
                                             "rendition": key == clip ? variant : LibraryFixtures.id(16),
                                             "content": "audio", "available": true, "whole_file": true]
                return try json(["summary": row(key), "renditions": [choice], "media": ["music": music],
                                 "orderings": [], "artwork": [], "credits": [], "more_credits": false])
            case base + "open":
                let input = try body()
                let key = try item(XCTUnwrap(input["target"] as? [String: Any]))
                let first = key == clip
                XCTAssertEqual(input["presentation"] as? String, "audio")
                let piece: [String: Any] = [
                    "id": first ? part : LibraryFixtures.id(17), "asset": LibraryFixtures.id(first ? 8 : 18),
                    "asset_revision": 1, "extent": ["kind": "whole"], "duration_ms": 4000
                ]
                let manifest: [String: Any] = [
                    "target": ["library": library, "item": key], "kind": "music.recording",
                    "edition": first ? edition : LibraryFixtures.id(15), "rendition": first ? variant : LibraryFixtures.id(16),
                    "content": "audio", "revision": 1, "parts": [piece]
                ]
                let resource = ["id": first ? lease : LibraryFixtures.id(19), "expires_at": "2099-01-01T00:00:00Z"]
                return try json(["manifest": manifest, "presentation": "audio", "delivery": "catalog_resource", "lease": resource])
            case base + "play-queue":
                let action = try XCTUnwrap(body()["action"] as? [String: Any])
                let order = try XCTUnwrap(action["remember"] as? [String: Any])
                let at = try XCTUnwrap(order["at"] as? Int)
                XCTAssertEqual(order["lease"] as? String, at == 0 ? lease : LibraryFixtures.id(19))
                queueSlots.append(at)
                let result: [String: Any] = ["id": try XCTUnwrap(order["id"] as? String),
                                             "sequence": try XCTUnwrap(order["sequence"] as? Int)]
                return try json(["stored": result])
            case base + "position":
                let input = try body()
                let command = try XCTUnwrap(input["command"] as? [String: Any])
                let evidence = try XCTUnwrap(input["evidence"] as? [String: Any])
                let key = try XCTUnwrap(evidence["lease"] as? String)
                XCTAssertTrue([lease, LibraryFixtures.id(19)].contains(key))
                XCTAssertEqual(command["expected_revision"] as? Int, revisions[key, default: 0])
                revisions[key, default: 0] += 1
                if evidence["finished"] as? Bool == true { completedTracks.append(key == lease ? clip : second) }
                return try json(["operation_id": try XCTUnwrap(command["operation_id"] as? String),
                                 "revision": revisions[key, default: 0]])
            default:
                let first = request.path.hasPrefix(base + library + "/" + clip + "/")
                let identifiers = first ? [library, clip, edition, variant, part] :
                    [library, second, LibraryFixtures.id(15), LibraryFixtures.id(16), LibraryFixtures.id(17)]
                XCTAssertEqual(request.path, base + identifiers.joined(separator: "/") + "/1/1")
                XCTAssertEqual(request.headers["x-ferrex-catalog-lease"], first ? lease : LibraryFixtures.id(19))
                let range = try XCTUnwrap(request.headers["Range"])
                let limits = range.dropFirst(6).split(separator: "-").compactMap { Int($0) }
                guard limits.count == 2, limits[0] >= 0, limits[0] <= limits[1], limits[1] < movie.count,
                      range.hasPrefix("bytes=") else { throw NativeRequestError.invalidPath }
                let payload = movie.subdata(in: limits[0]..<(limits[1] + 1))
                playedParts.insert(first ? clip : second)
                return NativeResponse(status: 206, headers: [
                    "Content-Type": "audio/wav", "x-ferrex-catalog-version": "1",
                    "Content-Range": "bytes \(limits[0])-\(limits[1])/\(movie.count)"
                ], body: payload)
            }
        }

        func browser() async throws -> CatalogBrowser {
            let source = FakeLibraryServer()
            let data = LiveClientData(transport: source.transport(), send: { [self] in try await send($0) })
            live = data
            data.follow(.ready(CorpusSession.identity(permitted: exists ? [library] : [])))
            await data.librariesReady()
            let connection = try CatalogConnection(data: data, session: XCTUnwrap(data.featureSession), mediaOwner: self)
            let browser = CatalogBrowser(connection: connection, permitted: { true }, viewing: { _, _, _, _ in
                XCTFail("Unexpected film request")
                return false
            }, dismiss: {})
            await browser.act(.refresh, shown: browser.screen.visit)
            return browser
        }
    }

    private func movie() async throws -> Data {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: url) }
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 160, AVVideoHeightKey: 96,
            AVVideoCompressionPropertiesKey: [AVVideoMaxKeyFrameIntervalKey: 10]
        ])
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 160, kCVPixelBufferHeightKey as String: 96
        ])
        guard writer.canAdd(input) else { throw NativeRequestError.undecodable }
        writer.add(input)
        guard writer.startWriting() else { throw NativeRequestError.undecodable }
        writer.startSession(atSourceTime: .zero)
        let end = ContinuousClock.now.advanced(by: .seconds(20))
        for frame in 0..<60 {
            while !input.isReadyForMoreMediaData {
                guard writer.status == .writing, ContinuousClock.now < end else { throw NativeRequestError.undecodable }
                try await Task.sleep(for: .milliseconds(10))
            }
            var buffer: CVPixelBuffer?
            guard let pool = adaptor.pixelBufferPool,
                  CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer) == kCVReturnSuccess,
                  let buffer else { throw NativeRequestError.undecodable }
            CVPixelBufferLockBaseAddress(buffer, [])
            memset(CVPixelBufferGetBaseAddress(buffer)!, Int32(frame * 4), CVPixelBufferGetDataSize(buffer))
            CVPixelBufferUnlockBaseAddress(buffer, [])
            guard adaptor.append(buffer, withPresentationTime: CMTime(value: Int64(frame), timescale: 10)) else {
                throw NativeRequestError.undecodable
            }
        }
        input.markAsFinished()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            writer.finishWriting { continuation.resume() }
        }
        guard writer.status == .completed else { throw NativeRequestError.undecodable }
        return try Data(contentsOf: url)
    }

    // A separate UIKit test window doesn't receive the app's SwiftUI scene
    // transitions. Drive the same foreground and pause inputs as LibraryScreen.
    @MainActor @Observable
    final class Scene {
        var phase: ScenePhase = .active
    }

    private struct Host: View {
        let browser: CatalogBrowser
        let scene: Scene

        var body: some View {
            if browser.screen.playback != nil {
                PersonalPlayback(browser: browser, phase: scene.phase)
            } else if browser.selected != nil {
                PersonalLibraryContent(browser: browser, layout: .wide, canPlay: true)
            }
        }
    }

    private func present(_ browser: CatalogBrowser, in lifecycle: Scene) throws -> UIWindow {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let content = Host(browser: browser, scene: lifecycle)
        let host = UIHostingController(rootView: content)
        window.rootViewController = host
        window.isHidden = false
        host.view.layoutIfNeeded()
        return window
    }

    private func containsVideo(_ view: UIView, for engine: AVPlayer) -> Bool {
        if let layer = view.layer as? AVPlayerLayer, layer.player === engine { return true }
        return view.subviews.contains { containsVideo($0, for: engine) }
    }

    func testAlbumTrackRowsKeepVideoAndArtistGridsSeparate() {
        let track = CatalogTitle(target: CatalogTarget(library: "music", item: "item"),
                                 kind: "music.recording", title: "Track", revision: 1, available: true,
                                 coverPath: nil, byline: "1.2 · 3:15 · Artist", gapFrom: nil)
        var screen = CatalogBrowser.Screen(visit: CatalogVisit(serial: 1, route: .titles(library: "music")))
        screen.shelf = "songs"
        screen.page = CatalogPage(library: "music", revision: 1, titles: [track], terms: [])
        XCTAssertEqual(screen.musicLayout, .tracks)
        screen.shelf = "library"
        screen.visit = CatalogVisit(serial: 2, route: .children(library: "music", parent: "a", scheme: "album"))
        XCTAssertEqual(screen.musicLayout, .tracks)
        screen.visit = CatalogVisit(serial: 3, route: .children(library: "music", parent: "a", scheme: "music_videos"))
        XCTAssertEqual(screen.musicLayout, .covers)
        screen.page = nil
        XCTAssertNil(screen.musicLayout)
    }

    func testSeriesPlayerUsesTheTicketAndWaitsForMissingEntries() async throws {
        let library = UUID().uuidString.lowercased()
        let show = UUID().uuidString.lowercased()
        func row(_ season: UInt32, _ episode: UInt32) -> DetailEpisode {
            DetailEpisode(id: UUID().uuidString.lowercased(), library: library, series: show,
                          seasonNumber: season, episodeNumber: episode, title: "Episode",
                          file: DetailPlaybackFile(id: UUID().uuidString.lowercased(), fileName: "test.mkv"))
        }
        let first = row(1, 1)
        let special = row(0, 1)
        let last = row(2, 1)
        let current = DetailPlaybackSubject(media: first.id, kind: .episode, library: library,
                                            file: try XCTUnwrap(first.file), series: show)
        let episodes = [first, special, last]
        func build(_ sequence: [String]?) async -> PlayerEpisodeQueue? {
            await PlayerEpisodeQueue.build(episodes, current: current, series: show,
                                           library: library, sequence: sequence)
        }
        let original = await build(nil)
        XCTAssertEqual(original?.entries.map(\.id), [first.id, last.id])
        let order = [last.id, first.id, special.id]
        let viewer = await build(order)
        XCTAssertEqual(viewer?.entries.map(\.id), order)
        XCTAssertEqual(viewer?.index, 1)
        let missing = await build([first.id, UUID().uuidString, last.id])
        XCTAssertNil(missing)
        let duplicate = await build([first.id, last.id, first.id])
        XCTAssertNil(duplicate)
    }

    func testMusicPreparesTheNextFileButChangesQueueAndHistoryOnlyOnOutput() async throws {
        // Four seconds of stereo PCM silence. No microphone, account, system
        // music library or network source is involved.
        let payload = 48_000 * 4 * 4
        var data = Data("RIFF".utf8)
        func put(_ value: Int, _ width: Int = 4) {
            for i in 0..<width { data.append(UInt8(truncatingIfNeeded: value >> (8 * i))) }
        }
        put(payload + 36)
        data.append(Data("WAVEfmt ".utf8))
        put(16); put(1, 2); put(2, 2)
        put(48_000); put(192_000); put(4, 2); put(16, 2)
        data.append(Data("data".utf8))
        put(payload)
        data.append(Data(count: payload))

        let server = Server(movie: data)
        server.family = "music"
        server.exists = true
        let browser = try await server.browser()
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        let features = try XCTUnwrap(server.live?.features)
        let session = try XCTUnwrap(features.session)
        store.bind(session.scope.authority)
        store.features = features
        browser.listeningStore = store
        defer { store.stopListening(); browser.close() }
        await browser.select(try XCTUnwrap(browser.browseLibraries.first))
        let first = try XCTUnwrap(browser.screen.page?.titles.first, browser.screen.notice ?? "No songs")
        await browser.show(first, from: browser.screen.visit, play: true)
        let output = try XCTUnwrap(store.listening, browser.screen.notice ?? "No listening session")
        let player = try XCTUnwrap(output.screen.playback)
        let engine = player.engine
        let original = player.playbackInstance
        try await playerEventually("two prepared WAV items in the same player", seconds: 20) {
            engine.items().count == 2 && player.deviceStation != nil
        }
        let station = try XCTUnwrap(player.deviceStation)
        let prepared = try XCTUnwrap(engine.items().last)
        XCTAssertTrue(player.listening)
        XCTAssertEqual(server.playedParts, [server.clip, server.second])
        XCTAssertEqual(output.screen.detail?.summary.title, "First")
        XCTAssertEqual(output.screen.order?.index, 0)
        XCTAssertFalse(server.queueSlots.contains(1))
        XCTAssertTrue(server.completedTracks.isEmpty)
        // Minimize and discard the browsing screen while the output runs.
        store.showingMusic = false
        browser.close()
        try await playerEventually("the second item advanced on the playback clock", seconds: 16) {
            player.playbackInstance != original && player.seconds > 0.1 && player.playing &&
                player.deviceStation != nil && !server.completedTracks.isEmpty
        }
        XCTAssertTrue(store.listening === output)
        XCTAssertTrue(output.screen.playback === player)
        XCTAssertTrue(engine.currentItem === prepared)
        XCTAssertEqual(output.screen.order?.index, 1)
        XCTAssertEqual(output.screen.detail?.summary.title, "Second")
        XCTAssertEqual(server.completedTracks, [server.clip])
        XCTAssertEqual(server.queueSlots.last, 1)
        XCTAssertNotEqual(station, player.deviceStation)
        player.pause()
        let settled = await player.finish()
        XCTAssertTrue(settled)
        XCTAssertEqual(server.completedTracks, [server.clip])
    }

    func testOrdinaryMusicAndAnimeUseTheLibraryPickerWithoutPersonalControls() async throws {
        for kind in [LibraryTypeChoice.music, .anime] {
            let server = Server(movie: Data())
            server.exists = true
            server.family = try XCTUnwrap(kind.preset)
            let browser = try await server.browser()
            defer { browser.close() }
            XCTAssertEqual(LibraryChoice.choices([], browser: browser).map(\.kind), [kind])
            XCTAssertEqual(LibraryTypeChoice.offered(creating: true, browser: browser), [.movies, .series, kind])
            XCTAssertTrue(browser.personalLibraries.isEmpty)
            XCTAssertTrue(browser.managed.isEmpty)
            XCTAssertFalse(browser.canCreate)
            XCTAssertEqual(server.pages, 0)
        }
    }

    func testReadyLibraryPickerIsScopedAndSwitchingDiscardsPendingDetails() async throws {
        let server = Server(movie: Data())
        server.exists = true
        server.enabled = false
        let store = BrowseStore(catalog: BrowseFixtureCatalog(), images: BrowseFixtureImages())
        store.bind(BrowseFixture.authority())
        let model = store.library
        await model.loadIfNeeded()
        let ordinary = model.libraries.map(LibraryChoice.indexed)
        let disabled = try await server.browser()
        XCTAssertEqual(LibraryChoice.choices(model.libraries, browser: disabled), ordinary)
        XCTAssertEqual(LibraryTypeChoice.offered(creating: true, browser: disabled), [.movies, .series])
        XCTAssertNil(disabled.screen.notice)
        disabled.close()

        server.enabled = true
        server.owner = false
        let browser = try await server.browser()
        defer { browser.close() }
        let options = LibraryChoice.choices(model.libraries, browser: browser)
        let privateRow = try XCTUnwrap(options.first { $0.kind == .personal })
        XCTAssertEqual(options.count, ordinary.count + 1)
        XCTAssertEqual(privateRow.name, "Journeys")
        XCTAssertFalse(browser.canCreate)
        XCTAssertTrue(browser.managed.isEmpty)
        XCTAssertFalse(browser.manage(try XCTUnwrap(browser.personalLibraries.first)))
        XCTAssertEqual(server.pages, 0)
        await privateRow.select(in: model, browser: browser)
        XCTAssertEqual(browser.selected?.id, server.library)
        XCTAssertEqual(server.pages, 1)
        let title = try XCTUnwrap(browser.screen.page?.titles.first)
        let visit = browser.screen.visit
        server.hold.held = ["api/v1/catalog/detail"]
        let pending = Task { @MainActor in await browser.show(title, from: visit, play: true) }
        await server.hold.waitForHeldRequest()
        let next = try XCTUnwrap(ordinary.last)
        await next.select(in: model, browser: browser)
        server.hold.release()
        await pending.value
        XCTAssertEqual(model.selectedLibrary?.id.value, next.id)
        XCTAssertNil(browser.selected)
        XCTAssertNil(browser.screen.page)
        XCTAssertNil(browser.screen.detail)
        XCTAssertNil(browser.screen.playback)
        XCTAssertEqual(server.ranges, 0)
        XCTAssertFalse(store.viewports.keys(recordedAfter: 0).contains { $0.contains(server.library) })
        browser.close()
        XCTAssertEqual(LibraryChoice.choices(model.libraries, browser: browser), ordinary)
    }

    func testBackFromVideoRevalidatesTheSelectedPageAndLeavingDiscardsIt() async throws {
        let server = Server(movie: Data())
        server.exists = true
        server.paginated = true
        let browser = try await server.browser()
        defer { browser.close() }
        let folder = try XCTUnwrap(browser.personalLibraries.first)
        await browser.select(folder)
        XCTAssertTrue(browser.screen.more)
        await browser.act(.next, shown: browser.screen.visit)
        let lake = try XCTUnwrap(browser.screen.page?.titles.first)
        XCTAssertEqual(lake.title, "Lake")
        await browser.show(lake, from: browser.screen.visit)
        XCTAssertEqual(browser.screen.detail?.summary.target, lake.target)
        await browser.act(.back, shown: browser.screen.visit)
        XCTAssertEqual(server.pages, 3)
        XCTAssertTrue(browser.screen.earlier)
        XCTAssertEqual(browser.screen.page?.titles.first?.target, lake.target)
        browser.deselect()
        await browser.select(folder)
        XCTAssertFalse(browser.screen.earlier)
        XCTAssertEqual(browser.screen.page?.titles.first?.title, "Beach")
    }

    func testManagementRechecksTheLibraryWithoutLoadingVideos() async throws {
        let server = Server(movie: Data())
        server.exists = true
        let browser = try await server.browser()
        defer { browser.close() }
        XCTAssertEqual(LibraryTypeChoice.offered(creating: true, browser: browser), [.movies, .series, .personal])
        XCTAssertEqual(LibraryTypeChoice.offered(creating: false, browser: browser), [.movies, .series])
        let source = try XCTUnwrap(server.live?.features)
        let page = AdministrationListPage(page: .libraries, source: source)
        // A movie outside this private-only grant must invalidate the
        // administration list, even with a valid personal directory.
        server.mixedDirectory = true
        await page.reload()
        XCTAssertNil(page.editor(.personalLibrary(server.library), browser: browser))
        server.mixedDirectory = false
        await page.reload()
        XCTAssertNotNil(page.editor(.library(nil)))
        XCTAssertNil(page.editor(.library(server.library)))
        XCTAssertNil(page.editor(.personalLibrary(server.library)))
        let editor = try XCTUnwrap(page.editor(.personalLibrary(server.library), browser: browser))
        await editor.load()
        XCTAssertTrue(editor.ready, editor.message ?? "")
        XCTAssertNil(editor.library)
        await browser.act(.scan, shown: browser.screen.visit)
        XCTAssertTrue(browser.screen.notice?.contains("1 changed") == true)
        await browser.act(.go(.sharing(library: server.library)), shown: browser.screen.visit)
        XCTAssertEqual(browser.screen.people.first?.username, "viewer")
        await browser.act(.back, shown: browser.screen.visit)
        XCTAssertEqual(server.pages, 0)
        XCTAssertNil(browser.screen.page)
        server.owner = false
        await browser.act(.check, shown: browser.screen.visit)
        XCTAssertTrue(browser.managed.isEmpty)
        XCTAssertFalse(browser.canCreate)
        XCTAssertNil(page.editor(.personalLibrary(server.library), browser: browser))
    }

    func testOwnerBrowsesDecodesResumesAndLosesAccessWhilePaused() async throws {
        let server = try await Server(movie: movie())
        let owner = try await server.browser()
        await owner.act(.go(.create), shown: owner.screen.visit)
        XCTAssertEqual(owner.screen.sources.map(\.name), ["Trips"])
        await owner.act(.create("Journeys", ["Trips"]), shown: owner.screen.visit)
        XCTAssertTrue(server.exists)
        XCTAssertTrue(owner.screen.libraries.isEmpty)
        owner.close()

        let browser = try await server.browser()
        // SwiftUI owns the first decoder run. The second login below also
        // exercises resuming without reusing the previous layer.
        let scene = Scene()
        let window = try present(browser, in: scene)
        defer { window.isHidden = true; browser.close() }
        let titles = CatalogRoute.titles(library: server.library)
        let detail = CatalogRoute.detail(library: server.library, item: server.clip)
        await browser.select(try XCTUnwrap(browser.managed.first))
        await browser.act(.scan, shown: browser.screen.visit)
        XCTAssertTrue(browser.screen.notice?.contains("1 changed") == true)
        await browser.act(.go(.sharing(library: server.library)), shown: browser.screen.visit)
        await browser.act(.share(try XCTUnwrap(browser.screen.people.first)), shown: browser.screen.visit)
        XCTAssertTrue(server.shared)
        await browser.act(.share(try XCTUnwrap(browser.screen.people.first)), shown: browser.screen.visit)
        XCTAssertFalse(server.shared)
        await browser.act(.back, shown: browser.screen.visit)
        let visit = browser.screen.visit
        let original = try XCTUnwrap(browser.screen.page?.titles.first)
        XCTAssertEqual(original.title, "Lake")
        let purple = await browser.cover(original, shown: visit)
        XCTAssertEqual(purple.flatMap { UIImage(data: $0)?.size.width }, 48)
        server.coverRevision += 1
        await browser.act(.check, shown: visit)
        let update = try XCTUnwrap(browser.screen.page?.titles.first)
        XCTAssertEqual(original.target, update.target)
        XCTAssertNotEqual(original.coverPath, update.coverPath)
        let stale = await browser.cover(original, shown: visit)
        XCTAssertNil(stale)
        let green = await browser.cover(update, shown: browser.screen.visit)
        XCTAssertEqual(green.flatMap { UIImage(data: $0)?.size.width }, 56)
        await browser.act(.scan, shown: browser.screen.visit)
        XCTAssertEqual(browser.screen.page?.titles.first, update)
        await browser.show(update, from: browser.screen.visit, play: true)
        let player = try XCTUnwrap(browser.screen.playback, browser.screen.notice ?? "")
        await Task.yield()
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        while player.engine.currentItem == nil && !player.stopped && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        let item = try XCTUnwrap(player.engine.currentItem)
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
        item.add(output)
        var frames = 0
        while ContinuousClock.now < deadline && !player.stopped && player.errorMessage == nil {
            let time = player.engine.currentTime()
            if output.hasNewPixelBuffer(forItemTime: time),
               output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil { frames += 1 }
            if frames >= 3 && player.seconds > 1 { break }
            try await Task.sleep(for: .milliseconds(25))
        }
        XCTAssertTrue(containsVideo(window, for: player.engine))
        XCTAssertNil(player.errorMessage)
        XCTAssertGreaterThanOrEqual(frames, 3, "Rate \(player.engine.rate), time \(player.seconds), ready \(player.ready), uncertain \(player.writer.uncertain)")
        XCTAssertGreaterThan(server.ranges, 1)
        scene.phase = .inactive
        let pause = ContinuousClock.now.advanced(by: .seconds(5))
        while !player.writer.uncertain && ContinuousClock.now < pause {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(player.writer.uncertain)
        XCTAssertEqual(player.engine.rate, 0)
        let drained = await player.finish()
        XCTAssertTrue(drained)
        XCTAssertTrue(server.retried)
        let paused = player.seconds
        XCTAssertGreaterThan(paused, 1)
        browser.close()
        window.isHidden = true
        XCTAssertNil(player.engine.currentItem)
        XCTAssertNil(server.media)

        let returning = try await server.browser()
        await returning.act(.go(titles), shown: returning.screen.visit)
        await returning.act(.go(detail), shown: returning.screen.visit)
        await returning.act(.play(replay: false), shown: returning.screen.visit)
        let resumed = try XCTUnwrap(returning.screen.playback)
        XCTAssertEqual(Double(try XCTUnwrap(resumed.playback.resumeMs)) / 1000, paused, accuracy: 0.002)
        let second = Task { @MainActor in await resumed.run { returning.revoke() } }
        defer { second.cancel(); returning.close() }
        let end = ContinuousClock.now.advanced(by: .seconds(15))
        while !resumed.stopped && resumed.seconds < paused + 0.1 && ContinuousClock.now < end {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertGreaterThan(resumed.seconds, paused)
        resumed.pause()
        server.allowed = false
        let revoked = ContinuousClock.now.advanced(by: .seconds(8))
        while !resumed.stopped && ContinuousClock.now < revoked {
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTAssertTrue(resumed.stopped)
        XCTAssertNil(resumed.engine.currentItem)
        XCTAssertNil(returning.screen.detail)
        XCTAssertNil(server.media)
    }

    func testRejectedAudioActivationDoesNotWriteAnUnplayedPosition() async throws {
        let server = try await Server(movie: movie())
        server.exists = true
        server.audioAllowed = false
        let browser = try await server.browser()
        defer { browser.close() }
        await browser.act(.go(.titles(library: server.library)), shown: browser.screen.visit)
        await browser.act(.go(.detail(library: server.library, item: server.clip)), shown: browser.screen.visit)
        await browser.act(.play(replay: true), shown: browser.screen.visit)
        let player = try XCTUnwrap(browser.screen.playback)
        let run = Task { @MainActor in await player.run { browser.revoke() } }
        defer { run.cancel() }
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while !player.stopped && player.errorMessage == nil && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(25))
        }
        XCTAssertTrue(player.ready)
        XCTAssertTrue(player.errorMessage?.contains("Audio output") == true)
        XCTAssertEqual(player.engine.rate, 0)
        let finished = await player.finish()
        XCTAssertTrue(finished)
        XCTAssertEqual(server.revision, 0)
        XCTAssertNil(server.bookmark)
    }

    /// Opens the fixture's title for a channel, as `PlayerController` does.
    @MainActor
    private final class Programmes: ChannelEngine {
        let server: Server
        /// What keeps the title from being opened.
        var trouble: ChannelDeliveryError?
        private(set) var starts = [UInt64]()
        private(set) var failures = [String?]()

        init(_ server: Server) { self.server = server }

        func playConfirmed(_ session: ChannelPlayerSession, request: DetailPlayRequest) { XCTFail("Only the library has it") }
        func resumeConfirmed(_ session: ChannelPlayerSession) { session.library?.screen.playback?.play() }
        func channelFinished(_ session: ChannelPlayerSession, failure: String?) { failures.append(failure) }
        func resolveLibrary(_ session: ChannelPlayerSession, item: ContentId, position: UInt64,
                            launch: UUID) async throws -> CatalogBrowser {
            starts.append(position)
            if let trouble { throw trouble }
            let browser = try await server.browser()
            await browser.act(.go(.titles(library: server.library)), shown: browser.screen.visit)
            await browser.act(.go(.detail(library: server.library, item: server.clip)), shown: browser.screen.visit)
            await browser.act(.play(replay: true, position: position), shown: browser.screen.visit)
            return browser
        }
    }

    private func programme() async throws -> (ChannelPortDouble, Programmes, ChannelPlayerSession, UUID) {
        let server = try await Server(movie: movie())
        server.exists = true
        let port = ChannelPortDouble(), engine = Programmes(server)
        port.invalidRoute = true
        port.finite = true
        port.startMs = 1_000
        let session = ChannelPlayerSession(title: "One slot", caller: PlayerHarness.caller, port: port, player: engine,
                                           patience: .init(pauses: [.milliseconds(20)], limit: .seconds(30)))
        session.begin(.resume)
        try await playerEventually("the title opens") { session.library != nil }
        XCTAssertEqual(engine.starts, [1_000])
        return (port, engine, session, try XCTUnwrap(session.launch))
    }

    private func place(_ launch: UUID, _ seconds: UInt64, ended: Bool = false) -> NativeChannelPosition {
        NativeChannelPosition(id: launch, positionMS: seconds * 1_000, durationMS: 60_000, ended: ended)
    }

    /// A title from the library stops within seconds once nobody confirms any more that it may play.
    func testAChannelsTitleFromTheLibraryGoesOnWhereItWasOnceTheServerIsBack() async throws {
        let (port, engine, session, launch) = try await programme()
        defer { session.close(nil) }
        let start = ContinuousClock.now
        session.observed(place(launch, 2), now: start)
        session.observed(place(launch, 13), now: start.advanced(by: .seconds(11)))
        try await playerEventually { port.writes.count == 1 }
        let first = try XCTUnwrap(session.library?.screen.playback)

        engine.trouble = .away
        session.lost(place(launch, 20))
        XCTAssertTrue(first.stopped)
        try await playerEventually { engine.starts.count >= 4 }
        XCTAssertTrue(session.awaitsServer)
        XCTAssertEqual(port.writes.count, 1, "the title is not to blame")
        engine.trouble = nil
        try await playerEventually("it opens once more") { session.library != nil }
        XCTAssertEqual(Set(engine.starts.dropFirst()), [20_000])
        XCTAssertFalse(session.awaitsServer)
        XCTAssertFalse(session.changing)
        XCTAssertEqual(session.launch, launch, "the channel has not moved on")
        session.observed(place(launch, 32), now: start.advanced(by: .seconds(60)))
        try await playerEventually { port.writes.count == 2 }
        let samples = port.writes.compactMap(\.1)
        XCTAssertEqual(samples.map(\.sequence), [1, 2])
        XCTAssertEqual(samples.first?.engine, samples.last?.engine)

        // Whoever paused it finds it paused.
        session.paused(place(launch, 33))
        try await playerEventually { port.writes.count == 3 && !session.changing }
        engine.trouble = .away
        session.lost(place(launch, 33))
        try await playerEventually { session.awaitsServer }
        engine.trouble = nil
        try await playerEventually { session.library != nil }
        let again = try XCTUnwrap(session.library?.screen.playback)
        let run = Task { @MainActor in await again.run {} }
        defer { run.cancel() }
        try await playerEventually("it loads", seconds: 15) { again.ready }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertFalse(again.playing)
        XCTAssertEqual(again.engine.rate, 0)
        session.resume()
        try await playerEventually("it plays once somebody wants it to", seconds: 15) { again.playing }
        XCTAssertEqual(port.writes.map(\.0), [.checkpoint, .checkpoint, .pause, .resume])
    }

    func testAnEndThatCouldNotBeSavedIsPlayedOnceMoreBeforeTheNextTitle() async throws {
        let (port, engine, session, launch) = try await programme()
        defer { session.close(nil) }
        session.lost(place(launch, 60, ended: true))
        try await playerEventually { session.library != nil }
        XCTAssertEqual(engine.starts, [1_000, 55_000])
        XCTAssertEqual(session.launch, launch)
        XCTAssertTrue(port.writes.isEmpty)
        session.ended(place(launch, 60, ended: true))
        try await playerEventually { session.library != nil && session.launch != launch }
        XCTAssertEqual(port.writes.map(\.0), [.ended])
        XCTAssertEqual(engine.starts, [1_000, 55_000, 1_000])
    }

    func testAChannelsTitleFromTheLibraryDoesNotComeBackForEver() async throws {
        // It may not be played any more.
        let (refusing, refused, first, one) = try await programme()
        refused.trouble = .changed
        first.lost(place(one, 20))
        try await playerEventually { first.done }
        XCTAssertEqual(refusing.writes.map(\.0), [.loadFailed])
        XCTAssertEqual(refused.failures.compactMap { $0 }.count, 1)

        // It stops again and again. Long after the last time that counts from the beginning.
        let (port, engine, session, launch) = try await programme()
        let now = ContinuousClock.now
        for (count, seconds) in [0, 1, 2, 63, 64, 65].enumerated() {
            session.lost(place(launch, 20), now: now.advanced(by: .seconds(seconds)))
            try await playerEventually("loss \(count)") { session.library != nil }
        }
        session.lost(place(launch, 20), now: now.advanced(by: .seconds(66)))
        try await playerEventually { session.done }
        XCTAssertEqual(engine.starts.count, 7)
        XCTAssertEqual(port.writes.map(\.0), [.loadFailed])

        // Nobody waits for it any more, and the channel is let go.
        let (away, gone, closed, last) = try await programme()
        gone.trouble = .away
        closed.lost(place(last, 20))
        try await playerEventually { closed.awaitsServer }
        away.away = true
        closed.close(nil)
        try await playerEventually { away.repeats >= 2 }
        XCTAssertFalse(closed.done)
        gone.trouble = nil
        away.away = false
        try await playerEventually { closed.done }
        XCTAssertEqual(away.writes.map(\.0), [.exit])
        XCTAssertEqual(away.writes.first?.1?.positionMs, 20_000)
        XCTAssertEqual(away.finished, [false])
        XCTAssertNil(closed.library)
    }

    func testMoviePlaybackAndEpisodeDetailsUseOrdinaryAuthorizedReferences() async throws {
        let base = "api/v1/catalog/"
        let resolve = "api/v1/media/references:resolve"
        let films = CorpusSession.movies
        let shows = CorpusSession.shows
        let scope: [String: Any] = ["account_id": CorpusSession.account, "server_id": CorpusSession.server,
                                    "policy_revision": 7, "corpus_revision": 11]
        let folders: [[String: Any]] = [
            ["id": films, "name": "Films", "family": "movies", "enabled": true, "private": false],
            ["id": shows, "name": "Shows", "family": "tvshows", "enabled": true, "private": false]
        ]
        var access = scope
        access["permitted_library_ids"] = [films, shows]
        access["verified_at"] = "2026-12-05T00:00:00Z"
        access["expires_at"] = "2026-12-05T01:00:00Z"
        func reply(_ value: [String: Any]) throws -> NativeResponse {
            let json: [String: Any] = ["status": "success", "data": ["version": "1", "scope": scope, "value": value]]
            return NativeResponse(status: 200, headers: ["x-ferrex-catalog-version": "1"],
                                  body: try JSONSerialization.data(withJSONObject: json))
        }

        for (film, profile) in [(true, false), (true, true), (false, false), (false, true)] {
            let fixture = CorpusDataFixture()
            await fixture.ready()
            fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
            let session = try XCTUnwrap(fixture.data.featureSession)
            let connection = try CatalogConnection(data: fixture.data, session: session)
            let library = film ? films : shows
            let item = LibraryFixtures.id(film ? 0x110 : 0x401)
            let target = ["library": library, "item": item]
            let title = film ? "Harbour" : "In Perpetuity"
            let kind = film ? "film.movie" : "tv.episode"
            let summary: [String: Any] = ["target": target, "title": title, "kind": kind, "revision": 1, "available": true]
            let edition = LibraryFixtures.id(0xe1)
            let rendition = LibraryFixtures.id(0xe2)
            let file = LibraryFixtures.id(0xf2)
            let choice: [String: Any] = ["edition": edition, "rendition": rendition, "content": "video",
                                         "available": true, "whole_file": true]
            let controls: [String: Any] = ["create": false, "scan": false, "owned": [String](),
                                           "anime_profiles": profile ? [library] : []]
            fixture.json.answer(base + "libraries", try reply(["access": access, "controls": controls, "libraries": folders]))
            fixture.json.answer(base + "page", try reply(["library": library, "revision": 1, "entries": [summary]]))
            fixture.json.answer(base + "detail", try reply(["summary": summary, "renditions": [choice],
                "orderings": [], "artwork": [], "credits": [], "more_credits": false]))
            if film || profile {
                let part: [String: Any] = ["id": LibraryFixtures.id(0xe3), "asset": file, "asset_revision": 1,
                                           "extent": ["kind": "whole"], "duration_ms": 60_000]
                let manifest: [String: Any] = ["target": target, "kind": kind, "edition": edition,
                    "rendition": rendition, "content": "video", "revision": 1, "parts": [part]]
                fixture.json.answer(base + "open", try reply(["manifest": manifest, "presentation": "video",
                                                               "delivery": "film_ticket"]))
            }
            if film {
                fixture.json.answer(resolve, corpus: ClientCoreCorpus.movieReference)
            } else {
                let answer = try JSONSerialization.jsonObject(with: ClientCoreCorpus.mediaReferences.body)
                var root = try XCTUnwrap(answer as? [String: Any])
                var data = try XCTUnwrap(root["data"] as? [String: Any])
                let rows = try XCTUnwrap(data["items"] as? [[String: Any]])
                data["items"] = [try XCTUnwrap(rows.dropFirst(3).first)]
                root["data"] = data
                fixture.json.answer(resolve, NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: root)))
            }
            var opened = false
            let browser = CatalogBrowser(connection: connection, permitted: { true }, viewing: { route, asset, label, current in
                XCTAssertTrue(current())
                XCTAssertEqual(route.item, ItemKey(kind: film ? .movie : .episode, media: item,
                                                   series: film ? nil : LibraryFixtures.id(0x201), library: library))
                XCTAssertEqual(asset, film ? file : nil)
                XCTAssertEqual(label, title)
                opened = true
                return true
            }, dismiss: {})
            browser.seriesPlayer = { route, asset, replay, current in
                XCTAssertTrue(profile)
                XCTAssertTrue(current())
                XCTAssertTrue(replay)
                XCTAssertEqual(route.item, ItemKey(kind: .episode, media: item, series: LibraryFixtures.id(0x201), library: shows))
                XCTAssertEqual(asset, file)
                opened = true
                return true
            }
            await browser.act(.refresh, shown: browser.screen.visit)
            XCTAssertTrue(browser.browseLibraries.isEmpty)
            XCTAssertNil(browser.animeProfile(film ? shows : films))
            if profile {
                await browser.select(try XCTUnwrap(browser.animeProfile(library)))
                XCTAssertEqual(browser.selected?.id, library)
            } else {
                XCTAssertNil(browser.animeProfile(library))
                await browser.act(.go(.titles(library: library)), shown: browser.screen.visit)
            }
            let selected = try XCTUnwrap(browser.screen.page?.titles.first)
            XCTAssertEqual(selected.target.item, item)
            await browser.act(.go(.detail(library: library, item: item)), shown: browser.screen.visit)
            await browser.act(film || profile ? .play(replay: profile) : .inspect, shown: browser.screen.visit)
            XCTAssertTrue(opened, browser.screen.notice ?? "")
            XCTAssertNil(browser.screen.playback)
            XCTAssertEqual(fixture.json.paths().last, resolve)
            XCTAssertFalse(fixture.json.paths().contains(base + "position"))
        }
    }

    func testBackgroundReadKeepsControlsLiveAndCannotOverrideBack() async throws {
        let server = Server(movie: Data())
        server.exists = true
        let browser = try await server.browser()
        defer { browser.close() }
        let titles = CatalogRoute.titles(library: server.library)
        await browser.act(.go(titles), shown: browser.screen.visit)
        await browser.act(.go(.detail(library: server.library, item: server.clip)), shown: browser.screen.visit)
        let visit = browser.screen.visit
        server.hold.held = ["api/v1/catalog/detail"]
        let pending = Task { @MainActor in await browser.act(.check, shown: visit) }
        await server.hold.waitForHeldRequest()
        XCTAssertFalse(browser.screen.busy)
        XCTAssertEqual(browser.screen.visit, visit)
        await browser.act(.back, shown: visit)
        server.hold.release()
        await pending.value
        XCTAssertEqual(browser.screen.visit.route, titles)
        XCTAssertNil(browser.screen.detail)
        XCTAssertEqual(browser.screen.page?.titles.first?.target.item, server.clip)
    }

    func testASecondLoginCannotAdoptAnInflightPrivateDetail() async throws {
        let server = Server(movie: Data())
        server.exists = true
        let browser = try await server.browser()
        let data = try XCTUnwrap(server.live)
        await browser.act(.go(.titles(library: server.library)), shown: browser.screen.visit)
        server.hold.held = ["api/v1/catalog/detail"]
        let visit = browser.screen.visit
        let pending = Task { @MainActor in
            await browser.act(.go(.detail(library: server.library, item: server.clip)), shown: visit)
        }
        await server.hold.waitForHeldRequest()
        data.follow(.signedOut(server: LibraryFixtures.server, reason: .signedOut))
        data.follow(.ready(CorpusSession.identity(permitted: [server.library])))
        server.hold.release()
        await pending.value
        XCTAssertFalse(browser.current)
        XCTAssertNil(browser.screen.detail)
        XCTAssertNil(browser.screen.page)
        XCTAssertTrue(browser.screen.libraries.isEmpty)
        browser.close()
    }

    func testAnOlderVisitCannotRepopulateAPrivateDetailAndVersionIsRequired() async throws {
        let server = Server(movie: Data())
        server.exists = true
        let browser = try await server.browser()
        await browser.act(.go(.titles(library: server.library)), shown: browser.screen.visit)
        server.hold.held = ["api/v1/catalog/detail"]
        let visit = browser.screen.visit
        let pending = Task { @MainActor in
            await browser.act(.go(.detail(library: server.library, item: server.clip)), shown: visit)
        }
        await server.hold.waitForHeldRequest()
        XCTAssertEqual(server.hold.waitingCount, 1)
        await browser.act(.back, shown: browser.screen.visit)
        server.hold.release()
        await pending.value
        XCTAssertNil(browser.screen.detail)
        XCTAssertEqual(browser.screen.visit.route, .titles(library: server.library))
        server.version = "2"
        await browser.act(.back, shown: browser.screen.visit)
        XCTAssertTrue(browser.screen.libraries.isEmpty)
        XCTAssertNil(browser.screen.notice)
        XCTAssertFalse(browser.canCreate)
        XCTAssertTrue(browser.personalLibraries.isEmpty)
        browser.close()
    }
}
