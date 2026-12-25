import Foundation
import Observation
import FerrexFoundation

/// Where the Server page asks: the session's request seam, bound to one login.
@MainActor
protocol ServerSource: AnyObject {
    func ask(_ request: NativeRequest) async throws -> NativeResponse
}

/// What is known of one part of the server, and why it is not more.
struct ServerPart<Known: Equatable & Sendable>: Equatable, Sendable {
    var known: Known?
    /// An older server, which has no such answer.
    var missing = false
    /// This account may not see it, as the server put it.
    var denied: String?
    /// Failures in a row.
    var failed = 0
    var trouble: ServerTrouble?

    /// Asking once more would come to the same.
    var over: Bool { missing || denied != nil }
}

enum ServerTrouble: Equatable, Sendable {
    case failed, notUnderstood
}

/// The server does not answer. What is known is from this time, if anything is.
struct ServerLoss: Equatable, Sendable {
    let since: Date?
}

/// How something ended that somebody pressed a button for.
struct ServerNotice: Equatable, Sendable {
    let text: String
    let wrong: Bool
    let number: Int
}

/// The server as its administrator watches it from a phone (Android's `ServerWatch`). One belongs
/// to one login, and the Server page shares it with the sign that leads there.
///
/// Nothing is asked by itself: `follow()` and `glance()` ask as long as their task runs.
@MainActor
@Observable
final class ServerWatch {
    private let line: ServerLine
    private let healthFeed: ServerFeed<ServerHealth>
    private let playbackFeed: ServerFeed<ServerPlayback>
    private let librariesFeed: ServerFeed<ServerLibraries>
    private let jobsFeed: ServerFeed<ServerJobs>
    /// The server's address as this login has it.
    private let origin: String?
    private let visit: @Sendable (URL) async -> Int?

    /// Where somebody answered, but not with a console.
    private var deserted: URL?
    private(set) var notice: ServerNotice?
    /// Whom to stop, while that waits for a yes.
    private(set) var question: ServerViewer?
    /// What was pressed and is not done yet.
    private var underway: Set<String> = []
    @ObservationIgnored private var notices = 0

    init(source: any ServerSource, origin: String? = nil,
         visit: @escaping @Sendable (URL) async -> Int? = { await ServerVisit.status(at: $0) },
         isCurrent: @escaping @MainActor () -> Bool = { true }, now: @escaping @MainActor () -> Date = { Date() },
         pause: @escaping @Sendable (Double) async throws -> Void = { try await Task.sleep(for: .seconds($0)) }) {
        let line = ServerLine(source: source, isCurrent: isCurrent, now: now, pause: pause)
        self.line = line
        self.origin = origin
        self.visit = visit
        healthFeed = ServerFeed("api/v1/admin/health", every: 15, line: line)
        playbackFeed = ServerFeed("api/v1/admin/playback", every: 5, line: line)
        librariesFeed = ServerFeed("api/v1/admin/libraries", every: 5, line: line)
        jobsFeed = ServerFeed("api/v1/admin/jobs", every: 5, line: line)
    }

    var health: ServerPart<ServerHealth> { healthFeed.part }
    var playback: ServerPart<ServerPlayback> { playbackFeed.part }
    var libraries: ServerPart<ServerLibraries> { librariesFeed.part }
    var jobs: ServerPart<ServerJobs> { jobsFeed.part }
    var loss: ServerLoss? { line.loss }
    var now: Date { line.now() }

    /// How many things need somebody, for the sign.
    var calls: Int { health.known?.needs.filter { $0.calls }.count ?? 0 }

    /// Where the browser finds a page of the console: at the address that this app uses too. No
    /// browser can use a direct connection, and then the server may name an address that it can.
    func console(page: String? = nil) -> URL? {
        ServerWords.console(origin, page: page) ?? ServerWords.console(health.known?.address, page: page)
    }

    /// Somebody answers there, but not with a console.
    var hasNoConsole: Bool { deserted != nil && deserted == console() }

    // MARK: Asking

    /// Asks again and again while the page is open.
    func follow() async {
        // How something ended while nobody looked is on the page anyway.
        notice = nil
        async let health: Void = healthFeed.follow()
        async let playback: Void = playbackFeed.follow()
        async let libraries: Void = librariesFeed.follow()
        async let jobs: Void = jobsFeed.follow()
        _ = await (health, playback, libraries, jobs)
    }

    /// Finds out whether a browser finds a console at `address`. One answer is enough.
    func lookForConsole(at address: URL?) async {
        while !(await findConsole(at: address)) {
            guard await line.waits(30) else { return }
        }
    }

    /// Asks for the sign: once when the app comes to the front, and then every few minutes.
    func glance() async {
        // An account that may not see it is not asked about again until it opens the page.
        while health.denied == nil, !Task.isCancelled {
            let old = healthFeed.toldAt.map { now.timeIntervalSince($0) >= Self.recently }
            if old ?? true { await healthFeed.look() }
            // An older server is asked again when the app comes back, in case it was updated.
            if health.over { return }
            guard await line.waits(Self.betweenGlances) else { return }
        }
    }

    /// Asks for everything at once, also for what was refused before.
    func refresh() async {
        let address = console()
        async let health: Void = healthFeed.look()
        async let playback: Void = playbackFeed.look()
        async let libraries: Void = librariesFeed.look()
        async let jobs: Void = jobsFeed.look()
        async let visited: Bool = findConsole(at: address)
        _ = await (health, playback, libraries, jobs, visited)
    }

    /// False if nobody answered. Then nothing is known, and it stays as it was.
    private func findConsole(at address: URL?) async -> Bool {
        guard let address else { return true }
        guard let status = await visit(address), !Task.isCancelled else { return false }
        deserted = status == 404 ? address : nil
        return true
    }

    // MARK: Doing

    var isLooking: Bool { underway.contains(Self.looking) }
    func isStopping(_ viewer: ServerViewer) -> Bool { underway.contains(about(viewer)) }
    func isOrdered(_ library: ServerLibrary) -> Bool { underway.contains(about(library)) }
    func isTrying(_ failure: ServerFailure) -> Bool { underway.contains(about(failure)) }

    /// Has the server look again, once somebody did something about `need`.
    @discardableResult
    func lookAgain(at need: ServerNeed) -> Task<Void, Never>? {
        let feed = healthFeed
        return act(Self.looking, "api/v1/admin/health/look", .object([:]), then: { await feed.look() }, said: {
            // Without a word it would seem that the button does nothing.
            let same = feed.part.known?.needs.contains { $0.key == need.key } ?? false
            return same ? "It is still the same" : nil
        })
    }

    func ask(toStop viewer: ServerViewer) {
        if viewer.key != nil, !isStopping(viewer) { question = viewer }
    }

    /// Whether the question is on the screen. Setting false is a no.
    var isAsking: Bool {
        get { question != nil }
        set { if !newValue { question = nil } }
    }

    /// The yes to the question about `viewer`, which can be gone from the screen already.
    @discardableResult
    func stop(_ viewer: ServerViewer) -> Task<Void, Never>? {
        question = nil
        guard let key = viewer.key else { return nil }
        let feed = playbackFeed
        return act(about(viewer), "api/v1/admin/playback/stop", key, then: { await feed.look() }, said: { "Stopped" })
    }

    @discardableResult
    func order(_ order: ServerScanOrder, for library: ServerLibrary) -> Task<Void, Never>? {
        let feed = librariesFeed
        return act(about(library), "api/v1/admin/libraries/\(library.id)/scan", .object(["do": .text(order.rawValue)]),
                   then: { await feed.look() }, said: { nil })
    }

    @discardableResult
    func tryAgain(_ failure: ServerFailure) -> Task<Void, Never>? {
        let feed = jobsFeed
        return act(about(failure), "api/v1/admin/jobs/try-again", failure.which, then: { await feed.look() },
                   said: { "It is being tried again" })
    }

    /// Whoever drew a notice has shown it.
    func heard(_ shown: ServerNotice) {
        if notice == shown { notice = nil }
    }

    private func about(_ viewer: ServerViewer) -> String { "stop \(viewer.key?.written ?? "")" }
    private func about(_ library: ServerLibrary) -> String { "scan \(library.id)" }
    private func about(_ failure: ServerFailure) -> String { "again \(failure.which.written)" }

    private func act(_ about: String, _ path: String, _ body: ServerToken, then look: @escaping @MainActor () async -> Void,
                     said: @escaping @MainActor () -> String?) -> Task<Void, Never>? {
        guard !underway.contains(about), line.isCurrent() else { return nil }
        underway.insert(about)
        return Task { @MainActor in
            let wrong = await line.post(path, body)
            // The list tells what came of it. Until then it is still on its way.
            await look()
            underway.remove(about)
            guard line.isCurrent(), let text = wrong ?? said() else { return }
            notices += 1
            notice = ServerNotice(text: text, wrong: wrong != nil, number: notices)
        }
    }

    private static let looking = "look again"
    private static let betweenGlances: Double = 5 * 60
    private static let recently: Double = 60
}

/// One part of what the server tells.
@MainActor
@Observable
final class ServerFeed<Known: Decodable & Equatable & Sendable> {
    private(set) var part = ServerPart<Known>()
    /// When the server told it last.
    @ObservationIgnored private(set) var toldAt: Date?
    @ObservationIgnored private var asked = 0
    @ObservationIgnored private var shown = 0
    private let path: String
    private let every: Double
    private let line: ServerLine

    init(_ path: String, every: Double, line: ServerLine) {
        self.path = path
        self.every = every
        self.line = line
    }

    func follow() async {
        await look()
        while !Task.isCancelled {
            // Whoever does not answer is asked less and less often.
            let slower = every * Double(1 << min(max(part.failed - 1, 0), 3))
            guard await line.waits(min(slower, max(every, 30))) else { return }
            if !part.over { await look() }
        }
    }

    func look() async {
        asked += 1
        let number = asked
        guard let answer = await line.get(path, as: Known.self), number > shown else { return }
        // An answer can be overtaken by that to a later question, which then counts.
        shown = number
        let next = line.takes(answer, over: part)
        if next.failed == 0, next.known != nil { toldAt = line.now() }
        if next != part { part = next }
    }
}

/// What came back from one question.
enum ServerAnswer<Known: Sendable>: Sendable {
    case known(Known)
    case refused(status: Int, words: String?)
    case notUnderstood
    /// Nobody answered.
    case silence
}

/// The line to the server that all parts share: who asks, and whether anybody answers.
@MainActor
@Observable
final class ServerLine {
    private(set) var loss: ServerLoss?
    @ObservationIgnored private var answeredAt: Date?
    let isCurrent: @MainActor () -> Bool
    let now: @MainActor () -> Date
    private let source: any ServerSource
    private let pause: @Sendable (Double) async throws -> Void

    init(source: any ServerSource, isCurrent: @escaping @MainActor () -> Bool, now: @escaping @MainActor () -> Date,
         pause: @escaping @Sendable (Double) async throws -> Void) {
        self.source = source
        self.isCurrent = isCurrent
        self.now = now
        self.pause = pause
    }

    /// False if whoever waits is gone in the meantime.
    func waits(_ seconds: Double) async -> Bool {
        do { try await pause(seconds) } catch { return false }
        return !Task.isCancelled
    }

    /// Nil if the answer belongs to nobody any more.
    func get<Known: Decodable & Sendable>(_ path: String, as type: Known.Type) async -> ServerAnswer<Known>? {
        let answer: ServerAnswer<Known>
        do {
            let response = try await source.ask(NativeRequest(path: path))
            answer = await Self.read(response)
        } catch let error as NativeRequestError {
            switch error {
            // The connection says itself what is wrong with it, and another login has its own watch.
            case .notReady, .stale: return nil
            case .tooLarge, .undecodable: answer = .notUnderstood
            default: answer = .silence
            }
        } catch {
            if error is CancellationError { return nil }
            answer = .silence
        }
        return isCurrent() && !Task.isCancelled ? answer : nil
    }

    /// Nil if it was done, and otherwise what to tell.
    func post(_ path: String, _ body: ServerToken) async -> String? {
        do {
            let response = try await source.ask(NativeRequest(.post, path: path, body: .json(Data(body.written.utf8))))
            if response.isSuccess { return nil }
            return ServerRefusal.sentence(response.body) ?? "The server answered with error \(response.status)."
        } catch {
            return "The server did not answer. This page shows whether it was done."
        }
    }

    func takes<Known: Equatable & Sendable>(_ answer: ServerAnswer<Known>, over part: ServerPart<Known>) -> ServerPart<Known> {
        var next = part
        next.failed += 1
        next.trouble = nil
        // One lost answer is not worth telling, unless there is nothing else to show.
        let tell = next.failed >= 2 || part.known == nil
        switch answer {
        case .known(let known):
            answeredAt = now()
            loss = nil
            return ServerPart(known: known)
        case .refused(let status, let words):
            if status == 404 || status == 403 {
                loss = nil
                return status == 404 ? ServerPart(missing: true) : ServerPart(denied: words ?? "")
            }
            // An expired sign-in is renewed by the connection a moment later.
            if tell, status != 401 || next.failed >= 2 { next.trouble = .failed }
        case .notUnderstood:
            if tell { next.trouble = .notUnderstood }
        case .silence:
            if tell, loss == nil { loss = ServerLoss(since: answeredAt) }
        }
        return next
    }

    /// Off the main actor, since a list can be long.
    private nonisolated static func read<Known: Decodable & Sendable>(_ response: NativeResponse) async -> ServerAnswer<Known> {
        guard response.isSuccess else {
            return .refused(status: response.status, words: ServerRefusal.words(response.body))
        }
        guard let known = try? response.decodeEnvelope(Known.self) else { return .notUnderstood }
        return .known(known)
    }
}

/// What the server says about a refusal, from the body of its answer.
enum ServerRefusal {
    private struct Detailed: Decodable {
        struct Detail: Decodable { let message: String }
        let error: Detail
    }
    private struct Short: Decodable { let error: String }

    static func words(_ body: Data) -> String? {
        let detailed = try? JSONDecoder().decode(Detailed.self, from: body).error.message
        let words = detailed ?? (try? JSONDecoder().decode(Short.self, from: body).error)
        return words.flatMap { $0.isEmpty ? nil : $0 }
    }

    /// The same, to stand alone.
    static func sentence(_ body: Data) -> String? {
        words(body).map { $0.hasSuffix(".") ? $0 : $0 + "." }
    }
}

/// What a browser gets at an address before anybody signs in. Nothing of the login goes along, and
/// nobody is sent on to another address.
enum ServerVisit {
    /// The status, or nil without an answer.
    static func status(at address: URL) async -> Int? {
        var request = URLRequest(url: address, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 10)
        request.httpMethod = "HEAD"
        let session = URLSession(configuration: .ephemeral, delegate: RefuseRedirects(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let answer = try? await session.data(for: request)
        return (answer?.1 as? HTTPURLResponse)?.statusCode
    }

    private final class RefuseRedirects: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask,
                        willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest,
                        completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }
}

extension LiveFeatureData: ServerSource {
    /// A refusal of these is no evidence about the libraries that this account may see.
    func ask(_ request: NativeRequest) async throws -> NativeResponse {
        guard let session, session.fullAccess else { throw NativeRequestError.notReady }
        let data = try current(session)
        let response = try await data.send(request)
        try data.requireCurrent(session)
        return response
    }
}
