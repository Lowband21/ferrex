#if canImport(AVFoundation) && canImport(Network)
import AVFoundation
import Foundation
import Network
import UniformTypeIdentifiers

/// A per-test HTTP origin. Credentials exist only in memory, and media requests
/// must carry the current playback cookie rather than the account credential.
/// This exercises the native HTTP/AVFoundation adapter, not production login.
/// Like the server, it refuses media once the current grant's window has ended.
/// It also records where a playback cookie arrives: on another path, under
/// another host name, or (on this media path) one this origin never issued.
/// Beside the file it can hold streams made of it and subtitle files, which the
/// server keeps at the same path under other queries.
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
    private var pacedPieceBytes: Int?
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
    private var streams: [String: Stream] = [:]
    private let screenKey = UUID().uuidString.lowercased()
    private var recording: [String: Data] = [:]
    private var subtitles: [String: Data] = [:]
    private var accountWishes: [String: String] = [:]
    private var markers: [[String: Any]] = []
    private var endedStreams = false
    private var subtitlesWait = false
    /// Answers that wait for `endStreams()` or `sendSubtitles()`.
    private var held: [@Sendable () -> Void] = []

    /// How a stream stops before its end: the server has given it up, and says
    /// so once `endStreams()` is called, or it says nothing any more, or it is
    /// away for some seconds.
    enum Stop: Equatable { case ended, silent, away(Int) }
    private struct Stream {
        let parts: [String: Data]
        let last: Set<String>
        let stop: Stop?
        var stopped: ContinuousClock.Instant?
    }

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

    /// The connection carries more, or less, from the next answer on.
    func pace(_ bytes: Int?) { lock.withLock { pacedPieceBytes = bytes } }

    /// End the current grant now, as a lapse, revocation or login rotation
    /// would: its cookie is refused and the next ticket is a new grant.
    func endGrant() {
        lock.withLock { grantExpiry = ContinuousClock.now }
    }

    /// What the account asks of every film, by its names on the wire: tickets bring it.
    func accountWants(_ wishes: [String: String]) { lock.withLock { accountWishes = wishes } }

    /// The file has its opening there, as tickets say of an episode.
    func opens(fromMS start: Int, toMS end: Int) {
        lock.withLock { markers = [["kind": "opening", "start_ms": start, "end_ms": end]] }
    }

    /// Hold a stream of `pieces` (see `pieces(durationSeconds:)`), with subtitles of the names in `words`: "Name 3" is
    /// the line of piece 3. It stops for good when piece `count` is asked for. Returns its name and what the server
    /// says to add to the address of the file.
    func addStream(_ pieces: [Data], words: [String] = [], stoppingAt count: Int? = nil, _ stop: Stop? = nil,
                   joiningLast joined: Int = 1) -> (session: String, address: String) {
        let session = UUID().uuidString.lowercased()
        let pieces = pieces.dropLast(joined) + [pieces.suffix(joined).reduce(Data(), +)]
        func address(_ part: String) -> String { "?transcode_session=\(session)&asset=\(part)" }
        func playlist(_ names: [String], header: String? = nil) -> Data {
            let map = header.map { "#EXT-X-MAP:URI=\"\(address($0))\"\n" } ?? ""
            let parts = names.enumerated().map { "#EXTINF:\($0 == names.count - 1 ? 4 * joined : 4),\n\(address($1))\n" }
            return Data(("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:\(4 * joined)\n#EXT-X-PLAYLIST-TYPE:VOD\n" + map
                         + parts.joined() + "#EXT-X-ENDLIST\n").utf8)
        }
        let numbers = pieces.indices.dropLast()
        let pictures = numbers.map { "\($0).m4s" }
        var parts = ["header.mp4": pieces[0], "video.m3u8": playlist(pictures, header: "header.mp4")]
        for (number, piece) in zip(numbers, pieces.dropFirst()) { parts["\(number).m4s"] = piece }
        var texts = ""
        for name in words {
            texts += "#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"text\",NAME=\"\(name)\",LANGUAGE=\"en\",DEFAULT=NO,AUTOSELECT=NO,URI=\"\(address("\(name).m3u8"))\"\n"
            parts["\(name).m3u8"] = playlist(numbers.map { "\(name)\($0).vtt" })
            for number in numbers {
                let begin = number * 4
                parts["\(name)\(number).vtt"] = Data(("WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:0\n\n"
                    + String(format: "%02d:%02d.500 --> %02d:%02d.500\n", begin / 60, begin % 60, (begin + 3) / 60, (begin + 3) % 60)
                    + "\(name) \(number)\n").utf8)
            }
        }
        parts["main.m3u8"] = Data(("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n" + texts
                                   + "#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=320x180,CLOSED-CAPTIONS=NONE\(words.isEmpty ? "" : ",SUBTITLES=\"text\"")\n"
                                   + address("video.m3u8") + "\n").utf8)
        lock.withLock {
            streams[session] = Stream(parts: parts, last: Set(count.map { pictures.dropFirst($0) } ?? []), stop: stop)
        }
        return (session, address("main.m3u8"))
    }

    /// Like the recorder, this EVENT timeline grows without changing
    /// earlier segments. The simulator supplies fMP4 pictures in memory.
    func publishRecording(_ pieces: [Data], through count: Int) -> String {
        let root = "/__ferrex_connect/\(capability)/api/v1/live/screens/\(mediaID.uuidString.lowercased())/"
        func part(_ name: String) -> String { "\(name)?key=\(screenKey)" }
        let index = root + part("index.m3u8")
        var files = [root + part("header.mp4"): pieces[0]]
        var playlist = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n"
            + "#EXT-X-PLAYLIST-TYPE:EVENT\n#EXT-X-START:TIME-OFFSET=0,PRECISE=YES\n"
            + "#EXT-X-MAP:URI=\"\(part("header.mp4"))\"\n"
        for (number, bytes) in pieces.dropFirst().prefix(count).enumerated() {
            let name = part("\(number).m4s")
            files[root + name] = bytes
            playlist += "#EXTINF:4.000,\n\(name)\n"
        }
        files[index] = Data(playlist.utf8)
        lock.withLock { recording = files }
        return index
    }

    /// Hold a subtitle file from beside the film. Returns its address as the server says it. A `late` one is on its
    /// way until `sendSubtitles()`.
    func addSubtitles(_ text: String, name: String, late: Bool = false) -> String {
        lock.withLock {
            subtitles[name] = Data(text.utf8)
            subtitlesWait = late
        }
        return "?subtitle=\(name)&format=srt"
    }

    /// Nil when no answer is to come. Call with the lock held.
    private func other(_ query: [URLQueryItem]) -> (Int, [String: String], Data)? {
        func value(_ name: String) -> String { query.first { $0.name == name }?.value ?? "" }
        if let text = subtitles[value("subtitle")] { return (200, ["Content-Type": "text/plain"], text) }
        let part = value("asset")
        guard var stream = streams[value("transcode_session")], let bytes = stream.parts[part] else { return (404, [:], Data()) }
        let missing = stream.last.contains(part)
        if missing, stream.stopped == nil {
            stream.stopped = .now
            streams[value("transcode_session")] = stream
        }
        // Pieces from before that may still be on their way.
        if let stopped = stream.stopped, missing || part.hasSuffix(".m3u8") {
            switch stream.stop {
            case .silent: return nil
            case .away(let seconds) where stopped.duration(to: .now) >= .seconds(seconds): break
            case .away: return (0, [:], Data())
            case .ended, nil: return (410, ["X-Media-Error": "playback-ended"], Data())
            }
        }
        let type = switch (part as NSString).pathExtension {
        case "m3u8": "application/vnd.apple.mpegurl"
        case "vtt": "text/vtt"
        default: "video/mp4"
        }
        return (200, ["Content-Type": type], bytes)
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
        let response: (Int, [String: String], Data)? = lock.withLock {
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
            if let piece = recording[target], method == "GET" || method == "HEAD" {
                if headers["authorization"] != nil || headers["cookie"] != nil {
                    leakedAccountHeaders += 1
                    return (401, [:], Data())
                }
                mediaRequests += 1
                let kind = target.contains(".m3u8?") ? "application/vnd.apple.mpegurl" : "video/mp4"
                return (200, ["Content-Type": kind, "Content-Length": String(piece.count)], method == "HEAD" ? Data() : piece)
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
                var ticket: [String: Any] = ["access_token": token, "expires_in": ticketLifetime, "transport": "cookie_v1",
                                             "cookie_name": "ferrex_playback_v1"]
                if !accountWishes.isEmpty { ticket["playback_defaults"] = accountWishes }
                if !markers.isEmpty { ticket["episode_sequence"] = ["episodes": [String](), "markers": markers] as [String: Any] }
                let body = try! JSONSerialization.data(withJSONObject: ["status": "success", "data": ticket])
                return (200, ["Content-Type": "application/json"], body)
            }
            let address = URLComponents(string: target)
            guard address?.percentEncodedPath == path else {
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
            if let query = address?.queryItems { return other(query) }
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
        guard let response else { return }
        guard response.0 > 0 else { close(connection, id: id); return }
        var responseHeaders = response.1
        responseHeaders["Content-Length"] = responseHeaders["Content-Length"] ?? String(response.2.count)
        responseHeaders["Connection"] = "close"
        responseHeaders["Cache-Control"] = "no-store"
        let head = "HTTP/1.1 \(response.0) Response\r\n" + responseHeaders.sorted(by: { $0.key < $1.key }).map { "\($0.key): \($0.value)\r\n" }.joined() + "\r\n"
        let payload = Data(head.utf8) + response.2
        let paced = response.1["Content-Type"] == "video/mp4" ? lock.withLock { pacedPieceBytes } : nil
        let answer = { @Sendable in self.send(payload, on: connection, id: id, paced: paced) }
        let waits = lock.withLock {
            guard response.0 == 410 && !endedStreams || response.1["Content-Type"] == "text/plain" && subtitlesWait else { return false }
            held.append(answer)
            return true
        }
        if !waits { answer() }
    }

    /// Say that the streams which stop are over. A player that hears this
    /// before it has begun shows nothing of what it has.
    func endStreams() { release { endedStreams = true } }
    func sendSubtitles() { release { subtitlesWait = false } }
    private func release(_ change: () -> Void) {
        let answers = lock.withLock {
            change()
            defer { held = [] }
            return held
        }
        queue.async { answers.forEach { $0() } }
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

    /// Changing frames, 10 per second. 16 s by default; the owner's
    /// resume cases need 120 s (30 s played and 60 s left to resume).
    @MainActor
    static func movie(durationSeconds: Int = 16, soundtrack: MatchedAudioFixture.Signal? = nil,
                      codec: AVVideoCodecType = .h264) async throws -> Data {
        guard (1...300).contains(durationSeconds) else { throw Failure.encoding }
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".mp4")
        defer { try? FileManager.default.removeItem(at: file) }
        let writer = try AVAssetWriter(outputURL: file, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true
        var compression: [String: Any] = [AVVideoMaxKeyFrameIntervalKey: 10]
        // The small test remuxer interleaves the packets in presentation order.
        if soundtrack != nil { compression[AVVideoAllowFrameReorderingKey] = false }
        let (input, adaptor) = try pictures(of: writer, codec: codec, compression: compression)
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
            try await draw(frame, with: adaptor, for: writer, until: deadline)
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

    /// The same frames cut as the server cuts its streams: a header, then
    /// pieces of four seconds that each begin with a whole picture.
    @MainActor
    static func pieces(durationSeconds: Int = 32) async throws -> [Data] {
        let pieces = Pieces()
        let writer = AVAssetWriter(contentType: .mpeg4Movie)
        writer.outputFileTypeProfile = .mpeg4AppleHLS
        writer.preferredOutputSegmentInterval = CMTime(value: 4, timescale: 1)
        writer.initialSegmentStartTime = .zero
        writer.delegate = pieces
        let (input, adaptor) = try pictures(of: writer, codec: .h264, compression: [
            AVVideoMaxKeyFrameIntervalKey: 10, AVVideoAllowFrameReorderingKey: false
        ])
        guard writer.startWriting() else { throw Failure.encoding }
        writer.startSession(atSourceTime: .zero)
        let deadline = ContinuousClock.now.advanced(by: .seconds(30))
        for frame in 0..<(durationSeconds * 10) { try await draw(frame, with: adaptor, for: writer, until: deadline) }
        input.markAsFinished()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            writer.finishWriting { continuation.resume() }
        }
        guard writer.status == .completed, pieces.all.count == durationSeconds / 4 + 1 else { throw Failure.encoding }
        return pieces.all
    }

    private final class Pieces: NSObject, AVAssetWriterDelegate, @unchecked Sendable {
        private let lock = NSLock()
        private var bytes: [Data] = []
        var all: [Data] { lock.withLock { bytes } }
        func assetWriter(_ writer: AVAssetWriter, didOutputSegmentData segmentData: Data, segmentType: AVAssetSegmentType) {
            lock.withLock { bytes.append(segmentData) }
        }
    }

    @MainActor
    private static func pictures(of writer: AVAssetWriter, codec: AVVideoCodecType, compression: [String: Any])
        throws -> (AVAssetWriterInput, AVAssetWriterInputPixelBufferAdaptor) {
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: codec, AVVideoWidthKey: 320, AVVideoHeightKey: 180,
            AVVideoCompressionPropertiesKey: compression
        ])
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 320, kCVPixelBufferHeightKey as String: 180
        ])
        guard writer.canAdd(input) else { throw Failure.encoding }
        writer.add(input)
        return (input, adaptor)
    }

    @MainActor
    private static func draw(_ frame: Int, with adaptor: AVAssetWriterInputPixelBufferAdaptor, for writer: AVAssetWriter,
                             until deadline: ContinuousClock.Instant) async throws {
        while !adaptor.assetWriterInput.isReadyForMoreMediaData {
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
    }
}
#endif
