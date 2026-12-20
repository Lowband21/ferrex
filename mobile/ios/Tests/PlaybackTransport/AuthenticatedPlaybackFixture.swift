#if canImport(AVFoundation) && canImport(Network)
import AVFoundation
import Foundation
import Network

/// A per-test HTTP origin. Credentials exist only in memory, and media requests
/// must carry the current playback cookie rather than the account credential.
/// This exercises the native HTTP/AVFoundation adapter, not production login.
/// Like the server, it refuses media once the current grant's window has ended.
/// It also records where a playback cookie arrives: on another path, under
/// another host name, or (on this media path) one this origin never issued.
final class AuthenticatedPlaybackFixture: @unchecked Sendable {
    enum Failure: Error { case setup, encoding, audioInput, audioTimeout, audioAppend, protocolViolation }
    struct Snapshot {
        let tickets: Int
        let mediaRequests: Int
        let rangeRequests: Int
        let distinctGrants: Int
        let leakedAccountHeaders: Int
        /// Authorized media requests that arrived after the first ticket's
        /// original window had ended.
        let mediaRequestsAfterFirstWindow: Int
        /// Every request this origin received, and those for another path.
        let requests: Int
        let requestsOutsideMediaPath: Int
        let cookiesOutsideMediaPath: Int
        /// Requests addressed to another host name (same address and port).
        let otherHostNameRequests: Int
        let cookiesToOtherHostName: Int
        /// Media-path requests carrying a playback cookie this origin never issued.
        let foreignCookies: Int
    }
    let mediaID: UUID
    /// Mirror the server's in-place renewal: a ticket asked for while the
    /// grant is live returns the same credential with a new window. Otherwise
    /// every ticket is a new grant (as after a lapse or a login rotation).
    private let renewsInPlace: Bool
    private let ticketLifetime: Int
    /// When set, each media response body is sent in pieces of this many bytes,
    /// one piece every 100 ms, so the player's loading outlasts a short window.
    private let pacedPieceBytes: Int?
    private let entityTag: String?
    private let parentID = UUID()
    /// The bridge-capability path segment; another origin may share it (and
    /// the media ID) to serve the very same path on another port.
    let capability: String
    private let login = UUID().uuidString
    private let bytes: Data
    private let listener: NWListener
    private let queue = DispatchQueue(label: "org.ferrex.tests.authenticated-playback")
    private let lock = NSLock()
    private var ready = false
    private var failed = false
    private var grant: String?
    private var grantExpiry: ContinuousClock.Instant?
    private var firstWindowEnd: ContinuousClock.Instant?
    private var mediaRequestsAfterFirstWindow = 0
    private var tickets = 0
    private var mediaRequests = 0
    private var rangeRequests = 0
    private var grantsUsed = Set<String>()
    private var leakedAccountHeaders = 0
    private var connections: [UUID: NWConnection] = [:]
    private var issued = Set<String>()
    private var requests = 0
    private var requestsOutsideMediaPath = 0
    private var cookiesOutsideMediaPath = 0
    private var otherHostNameRequests = 0
    private var cookiesToOtherHostName = 0
    private var foreignCookies = 0
    private var redirect: URL?

    init(bytes: Data, renewsInPlace: Bool = false, ticketLifetime: Int = 300, pacedPieceBytes: Int? = nil,
         strongValidator: Bool = false,
         mediaID: UUID = UUID(), capability: String = UUID().uuidString.lowercased()) throws {
        self.bytes = bytes
        entityTag = strongValidator ? "\"\(UUID().uuidString)\"" : nil
        self.mediaID = mediaID
        self.capability = capability
        self.renewsInPlace = renewsInPlace
        self.ticketLifetime = ticketLifetime
        self.pacedPieceBytes = pacedPieceBytes
        let parameters = NWParameters.tcp
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
        listener = try NWListener(using: parameters)
    }

    private var path: String {
        "/__ferrex_connect/\(capability)/api/v1/stream/\(mediaID.uuidString.lowercased())"
    }

    func start() async throws -> URL {
        listener.stateUpdateHandler = { [weak self] state in
            guard let self else { return }
            self.lock.withLock {
                switch state {
                case .ready: self.ready = true
                case .failed: self.failed = true
                default: break
                }
            }
        }
        listener.newConnectionHandler = { [weak self] connection in
            guard let self else { connection.cancel(); return }
            let id = UUID()
            self.lock.withLock { self.connections[id] = connection }
            connection.start(queue: self.queue)
            self.receive(connection, id: id, accumulated: Data())
        }
        listener.start(queue: queue)
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while ContinuousClock.now < deadline {
            let state = lock.withLock { (ready, failed) }
            if state.1 { throw Failure.setup }
            if state.0, let port = listener.port {
                return URL(string: "http://127.0.0.1:\(port.rawValue)\(path)")!
            }
            try await Task.sleep(for: .milliseconds(10))
        }
        throw Failure.setup
    }

    func stop() {
        listener.cancel()
        let active = lock.withLock {
            let active = Array(connections.values)
            connections.removeAll()
            return active
        }
        active.forEach { $0.cancel() }
    }

    func ticketRequest(stream: URL, authorized: Bool = true) -> URLRequest {
        var parts = URLComponents(url: stream, resolvingAgainstBaseURL: false)!
        parts.path += "/ticket"
        parts.queryItems = [URLQueryItem(name: "transport", value: "cookie_v1")]
        var request = URLRequest(url: parts.url!)
        if authorized { request.setValue("Bearer \(login)", forHTTPHeaderField: "Authorization") }
        return request
    }

    func snapshot() -> Snapshot {
        lock.withLock {
            Snapshot(tickets: tickets, mediaRequests: mediaRequests, rangeRequests: rangeRequests,
                     distinctGrants: grantsUsed.count, leakedAccountHeaders: leakedAccountHeaders,
                     mediaRequestsAfterFirstWindow: mediaRequestsAfterFirstWindow, requests: requests,
                     requestsOutsideMediaPath: requestsOutsideMediaPath, cookiesOutsideMediaPath: cookiesOutsideMediaPath,
                     otherHostNameRequests: otherHostNameRequests, cookiesToOtherHostName: cookiesToOtherHostName,
                     foreignCookies: foreignCookies)
        }
    }

    /// Answer authorized media requests with a redirect to `location`.
    func redirectMedia(to location: URL) {
        lock.withLock { redirect = location }
    }

    /// End the current grant now, as a lapse, revocation or login rotation
    /// would: its cookie is refused and the next ticket is a new grant.
    func endGrant() {
        lock.withLock { grantExpiry = ContinuousClock.now }
    }

    func currentMediaRequest(stream: URL) throws -> URLRequest {
        guard let token = lock.withLock({ grant }) else { throw Failure.protocolViolation }
        var request = URLRequest(url: stream)
        request.setValue("ferrex_playback_v1=\(token)", forHTTPHeaderField: "Cookie")
        return request
    }

    static func status(_ request: URLRequest, session: URLSession) async throws -> Int {
        do {
            let (_, response) = try await session.data(for: request)
            guard let response = response as? HTTPURLResponse else { throw Failure.protocolViolation }
            return response.statusCode
        } catch { throw Failure.protocolViolation } // Never report a URL-bearing transport error.
    }

    private func receive(_ connection: NWConnection, id: UUID, accumulated: Data) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 16 * 1024) { [weak self] data, _, complete, error in
            guard let self else { connection.cancel(); return }
            var received = accumulated
            if let data { received.append(data) }
            if let end = received.range(of: Data("\r\n\r\n".utf8)) {
                self.reply(connection, id: id, request: Data(received[..<end.lowerBound]))
            } else if error != nil || complete || received.count > 32 * 1024 {
                self.close(connection, id: id)
            } else {
                self.receive(connection, id: id, accumulated: received)
            }
        }
    }

    private func close(_ connection: NWConnection, id: UUID) {
        _ = lock.withLock { connections.removeValue(forKey: id) }
        connection.cancel()
    }

    private func reply(_ connection: NWConnection, id: UUID, request: Data) {
        guard let text = String(data: request, encoding: .utf8) else { close(connection, id: id); return }
        let lines = text.components(separatedBy: "\r\n")
        let first = lines[0].split(separator: " ")
        guard first.count == 3 else { close(connection, id: id); return }
        let method = String(first[0]), target = String(first[1])
        var headers: [String: String] = [:]
        for line in lines.dropFirst() {
            guard let colon = line.firstIndex(of: ":") else { continue }
            let key = line[..<colon].lowercased()
            guard headers[key] == nil else { close(connection, id: id); return }
            headers[key] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        let response: (Int, [String: String], Data) = lock.withLock {
            requests += 1
            let cookie = headers["cookie", default: ""].split(separator: ";").compactMap { entry -> String? in
                let pair = entry.trimmingCharacters(in: .whitespaces).split(separator: "=", maxSplits: 1)
                guard pair.count == 2, pair[0] == "ferrex_playback_v1" else { return nil }
                return String(pair[1]).trimmingCharacters(in: CharacterSet(charactersIn: "\""))
            }
            if let port = listener.port?.rawValue, headers["host"]?.lowercased() != "127.0.0.1:\(port)" {
                otherHostNameRequests += 1
                if !cookie.isEmpty { cookiesToOtherHostName += 1 }
                return (403, [:], Data())
            }
            if target == path + "/ticket?transport=cookie_v1" && method == "GET" {
                guard headers["authorization"] == "Bearer \(login)", headers["cookie"] == nil else {
                    return (401, [:], Data())
                }
                let now = ContinuousClock.now
                let token: String
                if renewsInPlace, let live = grant, let expiry = grantExpiry, now < expiry {
                    token = live
                } else {
                    let secret = (UUID().uuidString + UUID().uuidString).replacingOccurrences(of: "-", with: "").prefix(43)
                    token = "fp1.\(mediaID.uuidString.lowercased()).\(parentID.uuidString.lowercased()).\(secret)"
                }
                grant = token
                issued.insert(token)
                grantExpiry = now.advanced(by: .seconds(ticketLifetime))
                if firstWindowEnd == nil { firstWindowEnd = grantExpiry }
                tickets += 1
                let body = try! JSONSerialization.data(withJSONObject: ["status": "success", "data": [
                    "access_token": token, "expires_in": ticketLifetime, "transport": "cookie_v1", "cookie_name": "ferrex_playback_v1"
                ]])
                return (200, ["Content-Type": "application/json"], body)
            }
            guard target == path else {
                requestsOutsideMediaPath += 1
                if !cookie.isEmpty { cookiesOutsideMediaPath += 1 }
                return (404, [:], Data())
            }
            guard method == "GET" || method == "HEAD" else { return (404, [:], Data()) }
            if headers["authorization"] != nil { leakedAccountHeaders += 1; return (401, [:], Data()) }
            if cookie.contains(where: { !issued.contains($0) }) { foreignCookies += 1 }
            let now = ContinuousClock.now
            guard let grant, cookie == [grant], let expiry = grantExpiry, now < expiry else { return (401, [:], Data()) }
            mediaRequests += 1
            grantsUsed.insert(grant)
            if let firstWindowEnd, now > firstWindowEnd { mediaRequestsAfterFirstWindow += 1 }
            if let redirect { return (302, ["Location": redirect.absoluteString], Data()) }
            var result = ["Content-Type": "video/mp4", "Accept-Ranges": "bytes"]
            if let entityTag {
                result["ETag"] = entityTag
                if let expected = headers["if-range"], expected != entityTag { return (200, result, bytes) }
            }
            if let range = headers["range"] {
                guard range.hasPrefix("bytes="), !range.contains(",") else { return (416, [:], Data()) }
                let bounds = range.dropFirst(6).split(separator: "-", omittingEmptySubsequences: false)
                guard bounds.count == 2 else { return (416, [:], Data()) }
                let start: Int, end: Int
                if bounds[0].isEmpty, let suffix = Int(bounds[1]), suffix > 0 {
                    start = max(0, bytes.count - suffix); end = bytes.count - 1
                } else if let lower = Int(bounds[0]), lower >= 0, lower < bytes.count {
                    start = lower
                    if bounds[1].isEmpty { end = bytes.count - 1 }
                    else if let upper = Int(bounds[1]), upper >= lower { end = min(upper, bytes.count - 1) }
                    else { return (416, [:], Data()) }
                } else { return (416, [:], Data()) }
                rangeRequests += 1
                result["Content-Range"] = "bytes \(start)-\(end)/\(bytes.count)"
                result["Content-Length"] = String(end - start + 1)
                return (206, result, method == "HEAD" ? Data() : bytes.subdata(in: start..<(end + 1)))
            }
            result["Content-Length"] = String(bytes.count)
            return (200, result, method == "HEAD" ? Data() : bytes)
        }
        var responseHeaders = response.1
        responseHeaders["Content-Length"] = responseHeaders["Content-Length"] ?? String(response.2.count)
        responseHeaders["Connection"] = "close"
        responseHeaders["Cache-Control"] = "no-store"
        let head = "HTTP/1.1 \(response.0) Response\r\n" + responseHeaders.sorted(by: { $0.key < $1.key }).map { "\($0.key): \($0.value)\r\n" }.joined() + "\r\n"
        var payload = Data(head.utf8); payload.append(response.2)
        let media = response.1["Content-Type"] == "video/mp4"
        send(payload, on: connection, id: id, paced: media ? pacedPieceBytes : nil)
    }

    private func send(_ payload: Data, on connection: NWConnection, id: UUID, paced piece: Int?) {
        guard let piece, payload.count > piece else {
            connection.send(content: payload, completion: .contentProcessed { [weak self] _ in self?.close(connection, id: id) })
            return
        }
        let rest = payload.dropFirst(piece)
        connection.send(content: payload.prefix(piece), completion: .contentProcessed { [weak self] error in
            guard let self else { connection.cancel(); return }
            // The player cancelled this request (for example, to seek elsewhere).
            guard error == nil else { self.close(connection, id: id); return }
            self.queue.asyncAfter(deadline: .now() + .milliseconds(100)) {
                self.send(Data(rest), on: connection, id: id, paced: piece)
            }
        })
    }

    /// Changing H.264 frames, 10 per second. 16 s by default; the owner's
    /// resume cases need 120 s (30 s played and 60 s left to resume).
    @MainActor
    static func movie(durationSeconds: Int = 16, soundtrack: MatchedAudioFixture.Signal? = nil) async throws -> Data {
        guard (1...300).contains(durationSeconds) else { throw Failure.encoding }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: file) }
        let writer = try AVAssetWriter(outputURL: file, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true
        var compression: [String: Any] = [AVVideoMaxKeyFrameIntervalKey: 10]
        // The small test remuxer interleaves the packets in presentation order.
        if soundtrack != nil { compression[AVVideoAllowFrameReorderingKey] = false }
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 320, AVVideoHeightKey: 180,
            AVVideoCompressionPropertiesKey: compression
        ])
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 320, kCVPixelBufferHeightKey as String: 180
        ])
        guard writer.canAdd(input) else { throw Failure.encoding }
        writer.add(input)
        var sound: AVAssetWriterInput?
        if soundtrack != nil {
            let audio = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC, AVSampleRateKey: 48_000,
                AVNumberOfChannelsKey: 2, AVEncoderBitRateKey: 160_000
            ])
            guard writer.canAdd(audio) else { throw Failure.audioInput }
            writer.add(audio)
            sound = audio
        }
        guard writer.startWriting() else { throw Failure.encoding }
        writer.startSession(atSourceTime: .zero)
        let deadline = ContinuousClock.now.advanced(by: .seconds(max(30, durationSeconds)))
        for frame in 0..<(durationSeconds * 10) {
            while !input.isReadyForMoreMediaData {
                guard writer.status == .writing, ContinuousClock.now < deadline else { throw Failure.encoding }
                try await Task.sleep(for: .milliseconds(5))
            }
            var buffer: CVPixelBuffer?
            guard let pool = adaptor.pixelBufferPool,
                  CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer) == kCVReturnSuccess,
                  let buffer else { throw Failure.encoding }
            CVPixelBufferLockBaseAddress(buffer, [])
            let base = CVPixelBufferGetBaseAddress(buffer)!.assumingMemoryBound(to: UInt8.self)
            let stride = CVPixelBufferGetBytesPerRow(buffer)
            for y in 0..<180 { for x in 0..<320 {
                let offset = y * stride + x * 4
                base[offset] = UInt8((x + frame * 3) % 256)
                base[offset + 1] = UInt8((y + frame * 5) % 256)
                base[offset + 2] = UInt8((frame * 7) % 256)
                base[offset + 3] = 255
            } }
            CVPixelBufferUnlockBaseAddress(buffer, [])
            guard adaptor.append(buffer, withPresentationTime: CMTime(value: Int64(frame), timescale: 10)) else { throw Failure.encoding }
            if let sound, let soundtrack {
                while !sound.isReadyForMoreMediaData {
                    guard writer.status == .writing, ContinuousClock.now < deadline else { throw Failure.audioTimeout }
                    try await Task.sleep(for: .milliseconds(5))
                }
                guard sound.append(try MatchedAudioFixture.samples(frame: frame, signal: soundtrack)) else { throw Failure.audioAppend }
            }
        }
        sound?.markAsFinished()
        input.markAsFinished()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            writer.finishWriting { continuation.resume() }
        }
        guard writer.status == .completed else { throw Failure.encoding }
        return try Data(contentsOf: file)
    }
}
#endif
