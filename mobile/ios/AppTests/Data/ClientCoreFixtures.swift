import Foundation
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient

/// The account, server and libraries ferrex-client-core's fixtures name
/// (`ClientCoreCorpus`): server `…5e`, account `…acc`, policy 7, corpus 11,
/// a movie library `…a1` and a series library `…a2`.
enum CorpusSession {
    static let server = LibraryFixtures.id(0x5e)
    static let account = LibraryFixtures.id(0xacc)
    static let movies = LibraryFixtures.id(0xa1)
    static let shows = LibraryFixtures.id(0xa2)

    static func identity(serverID: String = server, policy: Int64 = 7, corpus: Int64 = 11,
                         permitted: [String] = [movies, shows]) -> NativeSessionIdentity {
        NativeSessionIdentity(
            authority: Authority(account: account, server: LibraryFixtures.server, epoch: 1, corpusRevision: UInt64(corpus)),
            access: AccessSnapshot(accountId: account, serverId: serverID, policyRevision: policy, corpusRevision: corpus,
                                   permittedLibraryIds: permitted, verifiedAt: "2026-12-05T00:00:00Z",
                                   expiresAt: "2026-12-05T01:00:00Z"),
            deviceID: UUID(uuidString: "00000000-0000-4000-8000-0000000000d1")!,
            deviceSessionID: UUID(uuidString: "00000000-0000-4000-8000-0000000000d2")!)
    }
}

/// The JSON side of a Ferrex server: answers by path, as queued (the last
/// answer of a path repeats), and records every request. A path with no
/// answer is a 404 with an empty body, as an older server's router answers.
/// A request whose caller was cancelled throws, as the session's seam
/// cancels the request and throws.
@MainActor
final class FakeJSONServer {
    private(set) var requests: [NativeRequest] = []
    private var answers: [String: [NativeResponse]] = [:]
    /// Per path: an error the seam throws instead of answering.
    var errors: [String: NativeRequestError] = [:]
    /// In the place of an answer: nobody gives one.
    static let silence = NativeResponse(status: 0)
    /// Paths whose answers wait for `release()`, as a slow server's do.
    var held: Set<String> = []
    private var waiting: [CheckedContinuation<Void, Never>] = []

    var waitingCount: Int { waiting.count }

    /// Wait for the first held send, allowing off-actor cache work to finish.
    /// Only that send stays held for release(). After a timeout even the
    /// first send must pass through so the test can report a missed request.
    func waitForHeldRequest() async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while waiting.isEmpty, ContinuousClock.now < deadline, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(2))
        }
        held.removeAll()
    }

    func release() {
        let resumed = waiting
        waiting = []
        for continuation in resumed { continuation.resume() }
    }

    func answer(_ path: String, _ responses: NativeResponse...) {
        answers[path] = responses
    }

    func answer(_ path: String, corpus: ClientCoreCorpus.Answer...) {
        answers[path] = corpus.map(Self.response)
    }

    /// A corpus answer as the server sends it: its status, `Retry-After` and bytes.
    static func response(_ answer: ClientCoreCorpus.Answer) -> NativeResponse {
        NativeResponse(status: answer.status, headers: answer.retryAfter.map { ["Retry-After": $0] } ?? [:],
                       body: answer.body)
    }

    func send(_ request: NativeRequest) async throws -> NativeResponse {
        requests.append(request)
        if held.contains(request.path) {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in waiting.append(continuation) }
        }
        try Task.checkCancellation()
        if let error = errors[request.path] { throw error }
        guard var queue = answers[request.path], let first = queue.first else { return NativeResponse(status: 404) }
        if queue.count > 1 {
            queue.removeFirst()
            answers[request.path] = queue
        }
        if first == Self.silence { throw NativeRequestError.unreachable }
        return first
    }

    func paths() -> [String] { requests.map(\.path) }

    func count(_ path: String) -> Int { requests.filter { $0.path == path }.count }
}

/// Live data for the corpus's account: library sync over `FakeLibraryServer`
/// (a movie library holding Arrival and Paddington 2, a series library holding
/// Severance) and the JSON reads over `FakeJSONServer`. No network or disk.
@MainActor
final class CorpusDataFixture {
    let library = FakeLibraryServer()
    let json = FakeJSONServer()
    lazy var data = LiveClientData(transport: library.transport(),
                                   send: { [json = self.json] request in try await json.send(request) },
                                   store: LibraryCacheStore())

    static let arrival = LibraryFixtures.Movie(id: LibraryFixtures.id(0x101), library: CorpusSession.movies, title: "Arrival",
                                               overview: "Linguists meet visitors.", genres: ["Science Fiction", "Drama"],
                                               poster: LibraryFixtures.id(0x9101))
    static let paddington = LibraryFixtures.Movie(id: LibraryFixtures.id(0x102), library: CorpusSession.movies,
                                                  title: "Paddington 2")
    /// Season 1 has four episodes, the third of them `…401` (the watch
    /// fixtures' item); season 2 has one.
    static let severance = LibraryFixtures.Series(
        id: LibraryFixtures.id(0x201), library: CorpusSession.shows, title: "Severance",
        seasons: [.init(id: LibraryFixtures.id(0x301), number: 1), .init(id: LibraryFixtures.id(0x302), number: 2)],
        episodes: [
            .init(id: LibraryFixtures.id(0x411), season: LibraryFixtures.id(0x301), seasonNumber: 1, number: 1,
                  name: "Good News About Hell"),
            .init(id: LibraryFixtures.id(0x412), season: LibraryFixtures.id(0x301), seasonNumber: 1, number: 2,
                  name: "Half Loop"),
            .init(id: LibraryFixtures.id(0x401), season: LibraryFixtures.id(0x301), seasonNumber: 1, number: 3,
                  name: "In Perpetuity"),
            .init(id: LibraryFixtures.id(0x414), season: LibraryFixtures.id(0x301), seasonNumber: 1, number: 4,
                  name: "The You You Are"),
            .init(id: LibraryFixtures.id(0x421), season: LibraryFixtures.id(0x302), seasonNumber: 2, number: 1,
                  name: "Hello, Ms. Cobel"),
        ])

    init() {
        library.libraries = [.init(id: CorpusSession.movies, name: "Movies", type: 0),
                             .init(id: CorpusSession.shows, name: "Shows", type: 1)]
        library.movies[CorpusSession.movies] = [1: (1, [Self.arrival, Self.paddington])]
        library.series[CorpusSession.shows] = [Self.severance.id: (1, Self.severance)]
    }

    /// Binds the data to `identity` and waits for the list and the movie library's sync.
    func ready(_ identity: NativeSessionIdentity = CorpusSession.identity()) async {
        data.follow(.ready(identity))
        await data.librariesReady()
    }

    /// Syncs the series library's whole archive, as Retry on it does.
    func syncShows() async {
        guard let scope = data.scope,
              let shows = data.repository.state.libraries.first(where: { $0.id == CorpusSession.shows }) else { return }
        await data.repository.syncSeriesLibrary(scope, shows)
    }
}

/// A JSON value compared structurally: objects by keys, never by order, and a
/// boolean never equals a number.
enum JSONValue: Decodable, Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSONValue].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSONValue].self))
        }
    }
}
