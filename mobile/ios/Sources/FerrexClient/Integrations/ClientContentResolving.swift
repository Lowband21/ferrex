import FerrexFoundation
import FerrexPresentationCore

/// Only typed references cross from a native URL into authenticated lookup.
/// Authority comes separately from the current session.
extension ClientContentTarget: SensitiveSessionValue {
    init?(_ target: NativeContentLink.Target) {
        switch target {
        case .media(let item): self = .media(item)
        case .collection(let id):
            guard let collection = BrowseID(id), collection.value == id else { return nil }
            self = .collection(collection)
        }
    }

    /// Check the resolver's actual destination against the original request.
    /// Missing placement may be filled by lookup in an authorized library.
    func accepts(_ surface: Surface, for identity: NativeSessionIdentity) -> Bool {
        switch (surface, self) {
        case (.collectionMembers(let current), .collection(let expected)):
            return current == expected.value
        case (.detail(let current), .media(let expected)):
            guard let library = current.library, identity.access.permittedLibraryIds.contains(library) else { return false }
            return current.kind == expected.kind && current.media == expected.media &&
                (expected.library == nil || library == expected.library) &&
                (expected.series == nil || current.series == expected.series)
        default: return false
        }
    }
}

@MainActor
protocol ClientContentResolving: AnyObject {
    func resolveContent(_ target: ClientContentTarget, for identity: NativeSessionIdentity) async throws -> Surface?
}
