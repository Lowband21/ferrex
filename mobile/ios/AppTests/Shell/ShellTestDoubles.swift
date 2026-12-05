import Foundation
import Observation
import FerrexPresentationCore
@testable import FerrexClient

/// Shell state kept in memory, with every write counted.
@MainActor
final class ShellMemoryStore: ShellStateStore {
    private(set) var slots: [ShellStoreScope: [ShellStoreSlot: Data]] = [:]
    private(set) var writes = 0

    func read(_ slot: ShellStoreSlot, scope: ShellStoreScope) -> Data? {
        slots[scope]?[slot]
    }

    func write(_ bytes: Data?, slot: ShellStoreSlot, scope: ShellStoreScope) {
        writes += 1
        if let bytes, !bytes.isEmpty {
            slots[scope, default: [:]][slot] = bytes
        } else {
            slots[scope]?[slot] = nil
        }
    }
}

/// A restore reader that records each request and answers from a script; with
/// the script used up it admits everything with the stored envelope.
actor ShellRecordingReader: ShellRestoreReader {
    enum Answer: Sendable {
        case admit(missing: [ItemKey])
        case fail
    }

    private var answers: [Answer]
    private(set) var requests: [ShellRestoreRequest] = []

    init(_ answers: [Answer] = []) {
        self.answers = answers
    }

    func read(_ request: ShellRestoreRequest) async -> ShellRestoreRead? {
        requests.append(request)
        let answer = answers.isEmpty ? Answer.admit(missing: []) : answers.removeFirst()
        switch answer {
        case .admit(let missing): return ShellRestoreRead(missingItems: missing, envelope: request.envelope)
        case .fail: return nil
        }
    }
}

/// A player slot that records what navigation asks of it.
@MainActor
@Observable
final class ShellFakePlayback: ShellPlaybackSlot {
    var nowPlaying: ShellNowPlaying?
    private(set) var stopped: [OpId] = []
    private(set) var presented = 0
    var onStop: (@MainActor (OpId) -> Void)?

    func stopPlayback(_ op: OpId) {
        stopped.append(op)
        onStop?(op)
    }

    func presentPlayer() {
        presented += 1
    }
}

/// Accounts, libraries and items shared by the shell tests.
enum ShellFixtures {
    static let server: ServerKey = "https://ferrex.test"
    static let libraryA = "6e617669-0000-4000-8000-000000001001"
    static let libraryB = "6e617669-0000-4000-8000-000000001002"
    static let series = ItemKey(kind: .series, media: "6e617669-0000-4000-8000-000000000001", series: nil, library: libraryA)
    static let episode = ItemKey(kind: .episode, media: "6e617669-0000-4000-8000-000000000003",
                                 series: "6e617669-0000-4000-8000-000000000001", library: libraryA)
    static let movieA = ItemKey(kind: .movie, media: "6e617669-0000-4000-8000-000000000004", series: nil, library: libraryA)
    static let movieB = ItemKey(kind: .movie, media: "6e617669-0000-4000-8000-000000000005", series: nil, library: libraryB)

    static func scope(account: AccountKey = "account-a", epoch: UInt64 = 1, corpus: UInt64 = 7,
                      login: ShellLoginGeneration = .known("login-1"),
                      libraries: [String] = [libraryA, libraryB]) -> ShellAccountScope {
        ShellAccountScope(authority: Authority(account: account, server: server, epoch: epoch, corpusRevision: corpus),
                          serverID: "server-1", loginGeneration: login, permittedLibraries: libraries)
    }

    static func storeScope(account: AccountKey = "account-a") -> ShellStoreScope {
        ShellStoreScope(server: server, account: account)
    }

    /// A fresh directory under the test host's temporary directory.
    static func directory() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appending(path: "ShellStateTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
}
