import CryptoKit
import Foundation
import FlatBuffers
import ImageIO
import UIKit
import UniformTypeIdentifiers
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// Fixture images, generated with ImageIO (the test target bundles no image
/// resources), and manifest answers built from the shared schema.
enum ArtworkFixtures {
    static let server = LibraryFixtures.server

    static func key(_ number: Int, _ category: ArtworkCategory = .poster,
                    _ backdropSize: ArtworkBackdropSize? = nil) -> ArtworkKey {
        ArtworkKey(iid: LibraryFixtures.id(number), category: category, backdropSize: backdropSize)!
    }

    /// The server's token for `key` in these fixtures: 64 lowercase hex digits.
    static func token(for key: ArtworkKey, revision: Int = 0) -> String {
        SHA256.hash(data: Data("\(key.cacheKey)#\(revision)".utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func identity(account: AccountKey = "alice", policy: Int64 = 1,
                         verifiedAt: String = "2026-12-05T00:00:00Z") -> NativeSessionIdentity {
        let base = LibraryFixtures.identity(account: account, permitted: [LibraryFixtures.id(1)], verifiedAt: verifiedAt)
        guard policy != 1 else { return base }
        return NativeSessionIdentity(
            authority: base.authority,
            access: AccessSnapshot(accountId: account, serverId: "server-1", policyRevision: policy, corpusRevision: 1,
                                   permittedLibraryIds: [LibraryFixtures.id(1)], verifiedAt: verifiedAt,
                                   expiresAt: "2026-12-05T01:00:00Z"),
            deviceID: base.deviceID, deviceSessionID: base.deviceSessionID)
    }

    /// An encoded `width` × `height` image: two colour blocks, so it is not flat.
    static func image(width: Int, height: Int, type: UTType = .jpeg, orientation: Int? = nil) -> Data {
        let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(red: 0.1, green: 0.4, blue: 0.8, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.setFillColor(red: 0.9, green: 0.6, blue: 0.1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: max(width / 2, 1), height: max(height / 3, 1)))
        let data = NSMutableData()
        let destination = CGImageDestinationCreateWithData(data as CFMutableData, type.identifier as CFString, 1, nil)!
        var properties: [CFString: Any] = [kCGImageDestinationLossyCompressionQuality: 0.8]
        if let orientation { properties[kCGImagePropertyOrientation] = orientation }
        CGImageDestinationAddImage(destination, context.makeImage()!, properties as CFDictionary)
        precondition(CGImageDestinationFinalize(destination), "fixture image did not encode")
        return data as Data
    }

    static let poster = image(width: 1_000, height: 1_500)

    /// One manifest entry, with raw status and category bytes so a newer
    /// server's values can be sent.
    struct Entry {
        var iid: String
        var category: Int8 = 0
        var status: Int8 = 0
        var token: String? = nil
        var retryAfter: UInt64 = 0
        var reason: String? = nil

        static func ready(_ key: ArtworkKey, token: String) -> Entry {
            Entry(iid: key.iid, category: key.category.wireValue, status: 0, token: token)
        }

        static func entry(_ key: ArtworkKey, _ status: ArtworkManifestStatus) -> Entry {
            switch status {
            case .ready(let token): Entry(iid: key.iid, category: key.category.wireValue, status: 0, token: token)
            case .pending(let delay): Entry(iid: key.iid, category: key.category.wireValue, status: 1, retryAfter: delay)
            case .failed(let reason): Entry(iid: key.iid, category: key.category.wireValue, status: 2, reason: reason)
            }
        }
    }

    /// An `ImageManifestResponse` holding `entries` in order.
    static func manifest(_ entries: [Entry]) -> Data {
        var builder = FlatBufferBuilder(initialSize: 256)
        var offsets: [Offset] = []
        for entry in entries {
            let token = entry.token.map { builder.create(string: $0) } ?? Offset()
            let reason = entry.reason.map { builder.create(string: $0) } ?? Offset()
            let start = ferrex_image_ImageManifestEntry.startImageManifestEntry(&builder)
            ferrex_image_ImageManifestEntry.add(iid: LibraryIdentity.flatBufferUuid(entry.iid), &builder)
            builder.add(element: entry.status, def: 0, at: 6)
            ferrex_image_ImageManifestEntry.add(token: token, &builder)
            builder.add(element: entry.category, def: 0, at: 10)
            ferrex_image_ImageManifestEntry.add(retryAfterMillis: entry.retryAfter, &builder)
            ferrex_image_ImageManifestEntry.add(failureReason: reason, &builder)
            offsets.append(ferrex_image_ImageManifestEntry.endImageManifestEntry(&builder, start: start))
        }
        let vector = builder.createVector(ofOffsets: offsets)
        let root = ferrex_image_ImageManifestResponse.createImageManifestResponse(&builder, entriesVectorOffset: vector)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    /// The keys an `ImageManifestRequest` names, in order.
    static func requestedKeys(_ body: Data) throws -> [ArtworkKey] {
        var buffer = ByteBuffer(bytes: Array(body))
        let request: ferrex_image_ImageManifestRequest = try getCheckedRoot(byteBuffer: &buffer)
        return request.queries.compactMap { query in
            ArtworkCategory(wireValue: query.category.rawValue).flatMap { ArtworkKey(iid: query.iid.canonical, category: $0) }
        }
    }

    /// A JSON manifest answer as the server's serde writes it, one result per
    /// sized key, in order.
    static func sizedManifest(_ results: [(ArtworkKey, ArtworkManifestStatus)]) -> Data {
        let entries: [[String: Any]] = results.map { key, status in
            let answer: [String: Any] = switch status {
            case .ready(let token): ["Ready": ["token": token, "byte_len": 1_234] as [String: Any]]
            case .pending(let delay): ["Pending": ["retry_after_ms": delay]]
            case .failed(let reason): ["Missing": ["reason": reason]]
            }
            return ["iid": key.iid, "imz": ["Backdrop": key.backdropSize?.wireName ?? ""], "status": answer]
        }
        return try! JSONSerialization.data(withJSONObject: ["results": entries])
    }

    struct MalformedRequest: Error {}

    /// The sized keys a JSON manifest request names, in order.
    static func requestedSizedKeys(_ body: Data) throws -> [ArtworkKey] {
        guard let object = try JSONSerialization.jsonObject(with: body) as? [String: Any],
              let requests = object["requests"] as? [[String: Any]] else { throw MalformedRequest() }
        return try requests.map { request in
            guard request.count == 2, let iid = request["iid"] as? String,
                  let imz = request["imz"] as? [String: String], imz.count == 1,
                  let tier = imz["Backdrop"].flatMap(ArtworkBackdropSize.init(wireName:)),
                  let key = ArtworkKey(iid: iid, category: .backdrop, backdropSize: tier) else { throw MalformedRequest() }
            return key
        }
    }

    static func jpegResponse(_ body: Data = poster, contentType: String? = "image/jpeg",
                             headers: [String: String] = [:]) -> NativeResponse {
        var fields = headers
        if let contentType { fields["Content-Type"] = contentType }
        return NativeResponse(status: 200, headers: fields, body: body)
    }

    /// Every `.art` file under `directory`.
    static func storedFiles(_ directory: URL) -> [URL] {
        let enumerator = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: nil)
        return (enumerator?.allObjects as? [URL] ?? []).filter { $0.pathExtension == "art" }
    }

    static func temporaryDirectory() -> URL {
        FileManager.default.temporaryDirectory.appending(path: "ferrex-artwork-tests-\(UUID().uuidString)",
                                                         directoryHint: .isDirectory)
    }

    /// Yields until `done` holds (or a bound passes).
    @MainActor
    static func settle(_ done: () -> Bool) async {
        for _ in 0..<5_000 where !done() {
            await Task.yield()
        }
    }

    /// Waits up to `seconds` of wall time for `done`.
    @MainActor
    static func eventually(seconds: Double = 5, _ done: () -> Bool) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !done(), Date() < deadline {
            try? await Task.sleep(for: .milliseconds(2))
        }
    }
}

/// The image routes of a fake server: manifest answers per key (Ready with
/// the fixture token unless told otherwise) on both legs (FlatBuffers, and
/// JSON for sized backdrops), blobs per token (the fixture
/// poster unless told otherwise), held requests that observe cancellation as
/// URLSession's would, and every request recorded.
@MainActor
final class FakeArtworkServer {
    /// Status per key; others are Ready with `ArtworkFixtures.token(for:)`.
    var statuses: [ArtworkKey: ArtworkManifestStatus] = [:]
    /// Pending answers a key gets before its status.
    var pendingRounds: [ArtworkKey: Int] = [:]
    /// Blob answers per token; others answer the fixture poster as JPEG.
    var blobs: [String: NativeResponse] = [:]
    var defaultBlob = ArtworkFixtures.poster
    /// Answers every manifest request instead, when set.
    var manifestOverride: NativeResponse?
    /// Answers every JSON (sized) manifest request instead, when set.
    var sizedManifestOverride: NativeResponse?
    /// Thrown for every request, as the session's seam would throw it.
    var failure: NativeRequestError?
    /// The next this many requests fail as an outage, then answers resume.
    var outages = 0
    var holdManifest = false
    var holdBlobs = false
    private(set) var requests: [NativeRequest] = []
    /// The keys each manifest request named.
    private(set) var manifestKeys: [[ArtworkKey]] = []
    /// Paths of held requests that were cancelled.
    private(set) var cancelled: [String] = []
    private var waiting: [UInt64: CheckedContinuation<Bool, Never>] = [:]
    private var serial: UInt64 = 0

    var waitingCount: Int { waiting.count }
    var blobRequests: [NativeRequest] { requests.filter { $0.path.hasPrefix("api/v1/images/blob/") } }
    var manifestRequests: [NativeRequest] { requests.filter { $0.path == ArtworkWire.manifestPath } }

    func transport(manifestBudget: Int = ArtworkBudget.standard.manifestBytes) -> NativeArtworkTransport {
        NativeArtworkTransport(send: { [self] request in try await self.send(request) }, manifestBudget: manifestBudget)
    }

    func release() {
        let held = waiting
        waiting = [:]
        for continuation in held.values { continuation.resume(returning: true) }
    }

    func send(_ request: NativeRequest) async throws -> NativeResponse {
        requests.append(request)
        let isManifest = request.path == ArtworkWire.manifestPath
        var keys: [ArtworkKey] = []
        var sized = false
        if isManifest {
            switch request.body {
            case .artwork?: throw NativeRequestError.undecodable
            case .flatBuffers(let body)?: keys = try ArtworkFixtures.requestedKeys(body)
            case .json(let body)?:
                keys = try ArtworkFixtures.requestedSizedKeys(body)
                sized = true
            case nil: break
            }
            manifestKeys.append(keys)
        }
        if let failure { throw failure }
        if outages > 0 {
            outages -= 1
            throw NativeRequestError.unreachable
        }
        if isManifest ? holdManifest : holdBlobs {
            guard await hold() else {
                cancelled.append(request.path)
                throw CancellationError()
            }
        }
        if isManifest {
            if let manifestOverride { return manifestOverride }
            if sized, let sizedManifestOverride { return sizedManifestOverride }
            let answers = keys.map { key -> (ArtworkKey, ArtworkManifestStatus) in
                if let rounds = pendingRounds[key], rounds > 0 {
                    pendingRounds[key] = rounds - 1
                    return (key, .pending(retryAfterMilliseconds: 1))
                }
                return (key, statuses[key] ?? .ready(token: ArtworkFixtures.token(for: key)))
            }
            if sized {
                return NativeResponse(status: 200, headers: ["Content-Type": "application/json"],
                                      body: ArtworkFixtures.sizedManifest(answers))
            }
            return NativeResponse(status: 200, headers: ["Content-Type": "application/x-flatbuffers"],
                                  body: ArtworkFixtures.manifest(answers.map { ArtworkFixtures.Entry.entry($0.0, $0.1) }))
        }
        let token = String(request.path.dropFirst("api/v1/images/blob/".count))
        return blobs[token] ?? ArtworkFixtures.jpegResponse(defaultBlob)
    }

    private func hold() async -> Bool {
        serial &+= 1
        let id = serial
        return await withTaskCancellationHandler {
            await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                guard !Task.isCancelled else {
                    continuation.resume(returning: false)
                    return
                }
                waiting[id] = continuation
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.cancelHold(id) }
        }
    }

    private func cancelHold(_ id: UInt64) {
        waiting.removeValue(forKey: id)?.resume(returning: false)
    }
}

/// A clock the tests move by hand.
@MainActor
final class ArtworkTestClock {
    var now = ContinuousClock.now

    func advance(_ duration: Duration) {
        now = now.advanced(by: duration)
    }
}

/// `LiveArtwork` over the fake server, with a disk cache in memory (or in
/// `directory`) and short Pending and outage delays.
@MainActor
final class ArtworkHarness {
    let server: FakeArtworkServer
    let disk: ArtworkDiskCache
    let clock: ArtworkTestClock
    let artwork: LiveArtwork

    static let testPolicy: LiveArtwork.Policy = {
        var policy = LiveArtwork.Policy.standard
        policy.manifestWindow = .milliseconds(5)
        policy.minimumPendingDelay = .milliseconds(1)
        policy.maximumPendingDelay = .milliseconds(5)
        policy.outageDelay = .milliseconds(1)
        policy.maximumOutageDelay = .milliseconds(4)
        return policy
    }()

    init(directory: URL? = nil, server: FakeArtworkServer = FakeArtworkServer(), policy: LiveArtwork.Policy = testPolicy) {
        let clock = ArtworkTestClock()
        self.server = server
        self.clock = clock
        disk = ArtworkDiskCache(directory: directory, budget: policy.budget.diskBytes)
        artwork = LiveArtwork(transport: server.transport(manifestBudget: policy.budget.manifestBytes), disk: disk,
                              policy: policy, now: { clock.now })
    }

    /// Binds `account` and waits for the disk to admit it.
    func bind(_ account: AccountKey = "alice", policy: Int64 = 1) async {
        artwork.follow(.ready(ArtworkFixtures.identity(account: account, policy: policy)))
        await artwork.diskSettled()
    }

    func poster(_ number: Int) async -> UIImage? {
        await artwork.image(for: BrowseImageKey(iid: LibraryFixtures.id(number), category: .poster))
    }
}
