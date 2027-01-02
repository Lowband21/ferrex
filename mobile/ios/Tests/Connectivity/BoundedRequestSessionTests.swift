#if os(iOS)
import Foundation
import XCTest
@testable import FerrexFoundation

/// The request session's byte limit, through the host's exchange, against
/// scripted answers. Each answer records how much of its body it handed over,
/// so a refusal that downloaded the answer first fails.
@MainActor
final class BoundedRequestSessionTests: XCTestCase {
    private let limit = 256 * 1024
    private let route = URL(string: "https://media.example/base")!

    func testAnAnswerAnnouncedOverTheLimitIsRefusedBeforeItsBody() async throws {
        let session = ScriptedAnswer.session()
        let answer = ScriptedAnswer(headers: ["Content-Length": String(limit + 1)], bodyBytes: limit + 1,
                                    bodyDelay: .seconds(2), pause: .milliseconds(100))
        defer { session.invalidateAndCancel(); answer.unregister() }
        do { _ = try await exchange(answer, in: session); XCTFail("an answer over the limit was returned") }
        catch { assertTooLarge(error) }
        try await eventually { answer.stopped }
        // None of the body, or at most its first piece if URLSession held the
        // headers back for it: far under the limit, so the length refused it.
        XCTAssertLessThanOrEqual(answer.delivered, ScriptedAnswer.piece, "the body was read before the answer was refused")
    }

    func testAnAnswerWithoutContentLengthIsCutOffOnceItPassesTheLimit() async throws {
        try await expectCutOff(headers: [:])
    }

    func testAnAnswerThatUnderstatesItsLengthIsCutOffOnceItPassesTheLimit() async throws {
        try await expectCutOff(headers: ["Content-Length": "1024"])
    }

    func testAnAnswerAtTheLimitArrivesWhole() async throws {
        let session = ScriptedAnswer.session()
        defer { session.invalidateAndCancel() }
        for headers in [["Content-Length": String(limit), "X-Ferrex-Probe": "1"], ["X-Ferrex-Probe": "1"]] {
            let answer = ScriptedAnswer(status: 201, headers: headers, bodyBytes: limit)
            defer { answer.unregister() }
            let answered = try await exchange(answer, in: session)
            XCTAssertEqual(answered.status, 201)
            XCTAssertEqual(answered.headers["x-ferrex-probe"], "1")
            XCTAssertEqual(answered.body, ScriptedAnswer.body(limit))
        }
    }

    func testBodilessAnswersAreNotJudgedByTheirContentLength() async throws {
        let session = ScriptedAnswer.session()
        let announced = ["Content-Length": String(4 * limit)]
        let head = ScriptedAnswer(headers: announced)
        let notModified = ScriptedAnswer(status: 304, headers: announced)
        defer { session.invalidateAndCancel(); head.unregister(); notModified.unregister() }
        let headAnswer = try await exchange(head, in: session, method: "HEAD")
        XCTAssertEqual(headAnswer.status, 200)
        XCTAssertTrue(headAnswer.body.isEmpty)
        let notModifiedAnswer = try await exchange(notModified, in: session)
        XCTAssertEqual(notModifiedAnswer.status, 304)
    }

    func testCancellingTheCallerCancelsTheTransfer() async throws {
        let session = ScriptedAnswer.session()
        let answer = ScriptedAnswer(headers: ["Content-Length": "16"], bodyBytes: 16, bodyDelay: .seconds(30))
        let early = ScriptedAnswer(headers: ["Content-Length": "16"], bodyBytes: 16, bodyDelay: .seconds(30))
        defer { session.invalidateAndCancel(); answer.unregister(); early.unregister() }
        let pending = Task { try await self.exchange(answer, in: session) }
        try await eventually { answer.started }
        pending.cancel()
        do { _ = try await pending.value; XCTFail("a cancelled request answered") }
        catch { XCTAssertTrue(error is CancellationError, "\(error)") }
        try await eventually { answer.stopped }

        // Cancelled before the transfer exists (the test holds the main actor,
        // so the task cannot start yet): it is cancelled once it does.
        let cancelled = Task { try await self.exchange(early, in: session) }
        cancelled.cancel()
        do { _ = try await cancelled.value; XCTFail("a cancelled request answered") }
        catch { XCTAssertTrue(error is CancellationError, "\(error)") }
    }

    func testReplacingTheRouteMakesTheAnswerStale() async throws {
        let session = ScriptedAnswer.session()
        let answer = ScriptedAnswer(headers: ["Content-Length": "16"], bodyBytes: 16, bodyDelay: .seconds(30))
        defer { session.invalidateAndCancel(); answer.unregister() }
        let generation = RouteGeneration()
        let pending = Task { try await self.exchange(answer, in: session, isCurrent: { generation.current }) }
        try await eventually { answer.started }
        // What `DirectConnectionHost.invalidate()` does: a new generation, then
        // the session's transfers cancelled.
        generation.current = false
        session.invalidateAndCancel()
        do { _ = try await pending.value; XCTFail("an answer on a replaced route was returned") }
        catch {
            guard case DirectConnectionHost.Failure.stale = error else { return XCTFail("expected .stale, got \(error)") }
        }
    }

    /// What a proxy says in the place of a server that is away is no answer,
    /// however long it is. The server's own errors are.
    func testAGatewayErrorIsAnAnswerOnlyFromTheServerItself() async throws {
        let session = ScriptedAnswer.session()
        defer { session.invalidateAndCancel() }
        for status in 502...504 {
            let own = ScriptedAnswer(status: status, headers: ["X-Ferrex-Boot": "one"])
            let proxy = ScriptedAnswer(status: status, headers: ["Content-Length": String(limit + 1)], bodyBytes: limit + 1)
            defer { own.unregister(); proxy.unregister() }
            let answered = try await exchange(own, in: session)
            XCTAssertEqual(answered.status, status)
            do {
                _ = try await exchange(proxy, in: session)
                XCTFail("a proxy's \(status) was returned")
            } catch {
                guard case DirectConnectionHost.Failure.unavailable = error else { return XCTFail("\(status): \(error)") }
            }
        }
        // No proxy says this for a server that is away.
        let failed = ScriptedAnswer(status: 500, headers: [:])
        defer { failed.unregister() }
        let answered = try await exchange(failed, in: session)
        XCTAssertEqual(answered.status, 500)
    }

    func testThePictureOfALookMayTakeMoreThanAMinute() async throws {
        let session = ScriptedAnswer.session()
        let answer = ScriptedAnswer(headers: ["Content-Type": "image/png"], bodyBytes: 16)
        defer { session.invalidateAndCancel(); answer.unregister() }
        for (folder, longer) in [("api/v1/", false), ("api/v1/users/me/look/pictures/", true)] {
            _ = try await exchange(answer, in: session, folder: folder)
            XCTAssertEqual(answer.patience > 60, longer, "\(folder) \(answer.patience)")
        }
    }

    // MARK: - Helpers

    /// 64 times the limit, 16 KiB at a time: refused once past the limit, and
    /// stopped long before the end.
    private func expectCutOff(headers: [String: String], file: StaticString = #filePath, line: UInt = #line) async throws {
        let session = ScriptedAnswer.session()
        let answer = ScriptedAnswer(headers: headers, bodyBytes: 64 * limit, pause: .milliseconds(1))
        defer { session.invalidateAndCancel(); answer.unregister() }
        do {
            _ = try await exchange(answer, in: session)
            XCTFail("an answer over the limit was returned", file: file, line: line)
        } catch { assertTooLarge(error, file: file, line: line) }
        try await eventually { answer.stopped }
        let delivered = answer.delivered
        XCTAssertGreaterThan(delivered, limit, "refused before it passed the limit", file: file, line: line)
        XCTAssertLessThan(delivered, answer.bodyBytes / 2, "the transfer went on after the refusal", file: file, line: line)
    }

    private func exchange(_ answer: ScriptedAnswer, in session: BoundedRequestSession, folder: String = "api/v1/",
                          method: String = "GET", isCurrent: () -> Bool = { true }) async throws -> NativeExchange {
        try await DirectConnectionHost.exchange(in: session, route: route, path: folder + answer.id, query: [],
                                                method: method, headers: [:], body: nil, limit: limit,
                                                isCurrent: isCurrent)
    }

    private func assertTooLarge(_ error: any Error, file: StaticString = #filePath, line: UInt = #line) {
        guard case DirectConnectionHost.Failure.tooLarge = error else {
            return XCTFail("expected .tooLarge, got \(error)", file: file, line: line)
        }
    }

    private func eventually(_ predicate: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<250 {
            if predicate() { return }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("the scripted answer did not get there", file: file, line: line)
    }
}

@MainActor
private final class RouteGeneration {
    var current = true
}

/// One answer a test scripts for the request session: a status and headers,
/// then `bodyBytes` bytes (byte i is i % 251) in 16 KiB pieces, the first
/// after `bodyDelay` and each next one after `pause`, until the body is sent
/// or the session stops the transfer. `ScriptedAnswerProtocol` serves it for
/// any URL whose last path component is `id`, until it is unregistered.
/// Answers are typed, as the server's are: URLSession holds an untyped
/// answer's headers back until it has sniffed the first bytes of its body.
final class ScriptedAnswer: @unchecked Sendable {
    static let piece = 16 * 1024
    let id = UUID().uuidString.lowercased()
    let status: Int
    let headers: [String: String]
    let bodyBytes: Int
    let bodyDelay: DispatchTimeInterval
    let pause: DispatchTimeInterval
    private let lock = NSLock()
    private var sent = 0
    private var responded = false
    private var halted = false
    private var interval = 0.0

    init(status: Int = 200, headers: [String: String], bodyBytes: Int = 0,
         bodyDelay: DispatchTimeInterval = .seconds(0), pause: DispatchTimeInterval = .seconds(0)) {
        self.status = status
        self.headers = ["Content-Type": "application/x-flatbuffers", "X-Content-Type-Options": "nosniff"]
            .merging(headers) { $1 }
        self.bodyBytes = bodyBytes
        self.bodyDelay = bodyDelay
        self.pause = pause
        Self.registry.add(self)
    }

    func unregister() { Self.registry.remove(id) }

    /// The status and headers were sent.
    var started: Bool { lock.withLock { responded } }
    /// The session stopped loading it (after the end, a refusal or a cancel).
    var stopped: Bool { lock.withLock { halted } }
    /// Body bytes handed to the session.
    var delivered: Int { lock.withLock { sent } }
    /// How long the last request waits for more, in seconds.
    var patience: Double { lock.withLock { interval } }

    static func body(_ count: Int, from offset: Int = 0) -> Data {
        Data((offset..<(offset + count)).map { UInt8($0 % 251) })
    }

    /// A session configured as the host's request session, answered by scripts.
    static func session() -> BoundedRequestSession {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.protocolClasses = [ScriptedAnswerProtocol.self]
        configuration.urlCache = nil
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        return BoundedRequestSession(configuration: configuration)
    }

    fileprivate static func lookup(_ url: URL?) -> ScriptedAnswer? {
        url.flatMap { registry.answer($0.lastPathComponent) }
    }
    fileprivate func markResponded(to request: URLRequest) {
        lock.withLock { responded = true; interval = request.timeoutInterval }
    }
    fileprivate func markStopped() { lock.withLock { halted = true } }
    fileprivate func record(_ count: Int) { lock.withLock { sent += count } }

    private final class Registry: @unchecked Sendable {
        private let lock = NSLock()
        private var answers: [String: ScriptedAnswer] = [:]
        func add(_ answer: ScriptedAnswer) { lock.withLock { answers[answer.id] = answer } }
        func remove(_ id: String) { _ = lock.withLock { answers.removeValue(forKey: id) } }
        func answer(_ id: String) -> ScriptedAnswer? { lock.withLock { answers[id] } }
    }
    private static let registry = Registry()
}

/// Serves `ScriptedAnswer`s. Body pieces are handed over from a private queue,
/// so the session can stop the transfer between any two of them.
final class ScriptedAnswerProtocol: URLProtocol, @unchecked Sendable {
    private let queue = DispatchQueue(label: "org.ferrex.tests.scripted-answer")
    private let lock = NSLock()
    private var halted = false

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        guard let url = request.url, let answer = ScriptedAnswer.lookup(url),
              let response = HTTPURLResponse(url: url, statusCode: answer.status, httpVersion: "HTTP/1.1",
                                             headerFields: answer.headers) else {
            client?.urlProtocol(self, didFailWithError: URLError(.badServerResponse))
            return
        }
        answer.markResponded(to: request)
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        queue.asyncAfter(deadline: .now() + answer.bodyDelay) { self.send(answer, from: 0) }
    }

    override func stopLoading() {
        lock.withLock { halted = true }
        ScriptedAnswer.lookup(request.url)?.markStopped()
    }

    private func send(_ answer: ScriptedAnswer, from offset: Int) {
        guard !lock.withLock({ halted }) else { return }
        guard offset < answer.bodyBytes else {
            client?.urlProtocolDidFinishLoading(self)
            return
        }
        let count = min(ScriptedAnswer.piece, answer.bodyBytes - offset)
        answer.record(count)
        client?.urlProtocol(self, didLoad: ScriptedAnswer.body(count, from: offset))
        queue.asyncAfter(deadline: .now() + answer.pause) { self.send(answer, from: offset + count) }
    }
}
#endif
