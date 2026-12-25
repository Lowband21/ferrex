import Foundation
import Observation
import FerrexFoundation
import FerrexConnectFfi
import FerrexPresentationCore

/// A capability for a particular library read. Do not retain another copy of
/// its keys or recreate the query from the current filter editor.
struct SavedQuerySource: Hashable, Sendable {
    let requestID: String
    let session: FeatureSession
    let capture: CollectionBrowseCaptureHandle

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.requestID == rhs.requestID && lhs.session == rhs.session
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(requestID)
        hasher.combine(session.generation)
    }
}

/// The operation owner provides the durable queue and controls dispatch.
/// Even an ambiguous error leaves the original command intact for a retry.
@MainActor
protocol CollectionWriter: AnyObject {
    func accept(_ command: CollectionWrite, for identity: NativeSessionIdentity) async throws -> CollectionSaveResult
    func outstanding(for identity: NativeSessionIdentity) async throws -> [CollectionWrite]
    func disposition(_ operation: String, resolve: Bool, for identity: NativeSessionIdentity) async throws -> CollectionSaveResult?
}

/// Client-facing dispositions, including a commit no longer visible to the
/// current user. Keep journals and transport errors out of the SwiftUI views.
enum CollectionSaveResult: Equatable, Sendable {
    case pending
    case unresolved
    case committed(available: Bool)
    case conflict
}

struct CollectionSaveTarget: Identifiable {
    enum Intent {
        case query(SavedQuerySource)
        case edit(CollectionHeader)
        case add(ItemKey)
    }

    let id = UUID()
    let session: FeatureSession
    let intent: Intent
}

extension LiveFeatureData {
    func writer(for session: FeatureSession) throws -> (any CollectionWriter, NativeSessionIdentity) {
        guard session.fullAccess, let identity = try current(session).verifiedIdentity, let writer = collectionWriter else {
            throw NativeRequestError.notReady
        }
        return (writer, identity)
    }

    func authoring(in session: FeatureSession) async throws -> CollectionAuthoringHandle {
        _ = try writer(for: session)
        let data = try current(session)
        return try await data.feature(collectionAuthoringCapabilities(), in: session, content: false) { answer in
            try CollectionAuthoringHandle.decode(grant: session.grant, status: answer.status,
                                                 retryAfter: answer.retryAfter, body: answer.body)
        }
    }

    func editable(_ header: CollectionHeader, using authoring: CollectionAuthoringHandle,
                  in session: FeatureSession) async throws -> CollectionEditBaseHandle {
        let data = try current(session)
        return try await data.feature(authoring.members(header: header), in: session, content: false) { answer in
            try authoring.snapshot(header: header, status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }
    }

    func preview(_ source: SavedQuerySource, using authoring: CollectionAuthoringHandle,
                 in session: FeatureSession) async throws -> CollectionBrowseBaseHandle {
        guard source.session == session else { throw NativeRequestError.stale }
        let data = try current(session)
        return try await data.feature(source.capture.preview(authoring: authoring), in: session, content: false) { answer in
            try source.capture.confirmed(authoring: authoring, status: answer.status,
                                         retryAfter: answer.retryAfter, body: answer.body)
        }
    }

    func addable(_ key: ItemKey, in session: FeatureSession) async throws -> ContentRoute {
        let data = try current(session)
        let id = try ContentId(key)
        guard let route = try await data.resolve([id], in: session)[id], route.matches(key) else {
            throw FeatureRequestError.Stale
        }
        return route
    }
}

/// One confirmation owns one operation. A transport failure can only retry
/// the exact command. No background task or UI refresh may resolve it.
@MainActor
@Observable
final class CollectionSubmission {
    let command: CollectionWrite
    let session: FeatureSession
    private(set) var busy = false
    private(set) var failed = false
    private(set) var result: CollectionSaveResult?
    private(set) var canResolve = false
    var isBuilder: Bool { command.kind == "create_from_proposal" }

    init(_ command: CollectionWrite, in session: FeatureSession, result: CollectionSaveResult? = nil) {
        self.command = command
        self.session = session
        self.result = result
    }

    func update(using features: LiveFeatureData, resolve: Bool = false) async {
        guard !busy else { return }
        switch result {
        case .conflict, .committed: return
        default: break
        }
        guard !resolve || result == .unresolved else { return }
        busy = true
        failed = false
        defer { busy = false }
        do {
            let (writer, identity) = try features.writer(for: session)
            let next: CollectionSaveResult?
            if result == nil {
                next = try await writer.accept(command, for: identity)
            } else {
                if resolve && !isBuilder {
                    let authoring = try await features.authoring(in: session)
                    guard authoring.actions().terminalResolution else { throw FeatureRequestError.Unsupported }
                }
                _ = try features.verified(identity)
                next = try await writer.disposition(command.operation, resolve: resolve, for: identity)
            }
            _ = try features.current(session)
            guard let next else { throw NativeRequestError.stale }
            result = next
            if case .committed = next { features.didSaveCollection() }
            if next == .unresolved && isBuilder {
                canResolve = true
            } else if next == .unresolved {
                let actions = try? await features.authoring(in: session)
                canResolve = actions?.actions().terminalResolution == true
            }
        } catch {
            failed = true
        }
    }
}

extension LiveFeatureData {
    func outstanding(in session: FeatureSession) async throws -> [CollectionSubmission] {
        let (writer, identity) = try writer(for: session)
        let commands = try await writer.outstanding(for: identity)
        _ = try current(session)
        return commands.map { command in
            // The directory and the draft must report the same receipt. A
            // cold launch has only the journal and always starts by checking.
            if let active = builder.submission, active.session == session,
               active.command == command, active.result != nil {
                return active
            }
            return CollectionSubmission(command, in: session, result: .pending)
        }
    }
}

/// Load a complete edit base only after a destination has been chosen.
/// Display a bounded part of the base. Rust retains every other row.
@MainActor
@Observable
final class CollectionEditor {
    let target: CollectionSaveTarget
    private let features: LiveFeatureData
    private(set) var loading = false
    private(set) var problem: String?
    private(set) var validation: String?
    private(set) var destinations = [CollectionHeader]()
    private(set) var original: CollectionEditBaseHandle?
    private(set) var preview: CollectionBrowseBaseHandle?
    private(set) var addition: ContentRoute?
    private(set) var removed = Set<String>()
    private(set) var moves = [CollectionMove]()
    private(set) var selection: CollectionHeader?
    private(set) var submission: CollectionSubmission?
    private(set) var rows = [CollectionEditRow]()
    private(set) var offset: UInt32 = 0
    private var authoring: CollectionAuthoringHandle?
    private var operation: String?
    var name = ""

    init(_ target: CollectionSaveTarget, features: LiveFeatureData) {
        self.target = target
        self.features = features
    }

    var ready: Bool {
        guard !loading, submission == nil, problem == nil else { return false }
        switch target.intent {
        case .query: return preview != nil && (selection == nil || original?.kind() == .browse)
        case .edit: return original != nil
        case .add: return original?.kind() == .manual && addition != nil
        }
    }

    func load() async {
        guard !loading, submission == nil else { return }
        loading = true
        defer { loading = false }
        problem = nil
        let session = target.session
        do {
            let actions = try await features.authoring(in: session)
            authoring = actions
            switch target.intent {
            case .edit(let header):
                try await choose(header, using: actions)
            case .query(let source):
                preview = try await features.preview(source, using: actions, in: session)
                // A missing directory must not turn an intended update into a create.
                destinations = try await features.directory(in: session).filter { $0.personal && !$0.manual }
            case .add(let key):
                guard actions.actions().manual else { throw FeatureRequestError.Unsupported }
                let route = try await features.addable(key, in: session)
                addition = route
                destinations = try await features.directory(in: session).filter {
                    $0.manual && $0.owned && $0.addKinds.contains(route.item.kind)
                        && ($0.libraryId == nil || $0.libraryId == route.libraryId)
                }
                if destinations.isEmpty { problem = "No editable collection accepts this title." }
            }
            operation = try features.current(session).makeRequestID()
        } catch {
            problem = "This collection can’t be saved with the current access or server version."
        }
    }

    func select(_ header: CollectionHeader?) async {
        guard !loading, submission == nil, let authoring else { return }
        guard header == nil || destinations.contains(where: { $0 == header }) else { return }
        loading = true
        defer { loading = false }
        problem = nil
        do {
            try await choose(header, using: authoring)
        } catch {
            problem = "This collection can’t be changed. Choose another collection or reload."
        }
    }

    private func choose(_ header: CollectionHeader?, using actions: CollectionAuthoringHandle) async throws {
        selection = header
        original = nil
        name = ""
        removed = []
        moves = []
        rows = []
        guard let header else { return }
        let base = try await features.editable(header, using: actions, in: target.session)
        switch target.intent {
        case .query: guard base.kind() == .browse else { throw FeatureRequestError.Unsupported }
        case .add: guard base.kind() == .manual else { throw FeatureRequestError.Unsupported }
        case .edit: guard [.manual, .live].contains(base.kind()) else { throw FeatureRequestError.Unsupported }
        }
        original = base
        name = base.title()
        show(offset: 0)
    }

    func show(offset: UInt32) {
        guard moves.isEmpty, let original else { return }
        self.offset = offset
        rows = original.window(offset: offset, limit: 100)
    }

    func toggle(_ key: String) {
        guard !loading, moves.isEmpty, submission == nil else { return }
        if !removed.insert(key).inserted { removed.remove(key) }
    }

    /// Limit interactive reordering to a complete visible order. Larger
    /// snapshots can still be renamed and have entries removed by key.
    func earlier(_ index: Int) {
        guard !loading, removed.isEmpty, let original, Int(original.count()) == rows.count,
              index > 0, rows.indices.contains(index), submission == nil else { return }
        moves.append(CollectionMove(key: rows[index].key, before: rows[index - 1].key))
        rows.swapAt(index, index - 1)
    }

    func save() async {
        guard ready, let operation else { return }
        loading = true
        defer { loading = false }
        validation = nil
        let session = target.session
        do {
            _ = try features.writer(for: session)
            let command: CollectionWrite
            if let preview {
                command = try preview.prepare(grant: session.grant, operation: operation, title: name, previous: original)
            } else if let original {
                let additions = addition.map { [CollectionAddition(key: operation, route: $0)] } ?? []
                let changes = CollectionChanges(title: addition == nil ? name : nil, removed: removed.sorted(),
                                                added: additions, moves: moves)
                command = try await Task.detached(priority: .userInitiated) {
                    try original.prepare(grant: session.grant, operation: operation, changes: changes)
                }.value
            } else {
                throw FeatureRequestError.Unsupported
            }
            _ = try features.current(session)
            let submission = CollectionSubmission(command, in: session)
            self.submission = submission
            await submission.update(using: features)
        } catch {
            validation = "Check the title and changes, then try again. The collection may have changed."
        }
    }
}
