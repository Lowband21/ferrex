import Foundation
import FerrexPresentationCore

/// A restore read (Android `PhoneRestoreRequest`): which of the stored stack's
/// items and collections still exist for the account, and the stored shell state
/// to admit with them.
public struct ShellRestoreRequest: Sendable {
    public let scope: ShellAccountScope
    /// The detail items the stack holds (Rust's `ResolveRestore`, at most 64).
    public let items: [ItemKey]
    /// The collections the stack holds.
    public let collections: [CollectionKey]
    /// The stored shell state waiting for admission; for a check of the live
    /// stack after a corpus change, the current one.
    public let envelope: ShellEnvelope?
}

/// A finished restore read (Android `PhoneRestoreRead`).
public struct ShellRestoreRead: Sendable {
    /// Items that no longer exist or are no longer visible to the account.
    public let missingItems: [ItemKey]
    /// Collections that no longer exist or are no longer visible.
    public let missingCollections: [CollectionKey]
    /// The shell state to admit, with library selections and viewports the
    /// account may no longer see removed; nil admits a fresh one. Ignored for a
    /// check of the live stack.
    public let envelope: ShellEnvelope?

    public init(missingItems: [ItemKey] = [], missingCollections: [CollectionKey] = [], envelope: ShellEnvelope?) {
        self.missingItems = missingItems
        self.missingCollections = missingCollections
        self.envelope = envelope
    }
}

/// The host half of `NavEffect.resolveRestore` (SHELL-05): existing authorized
/// library reads only, with no operation replay or playback preparation.
///
/// Seam (U4, then the client data layer's library sync): no implementation
/// ships with the shell, because only those reads can say whether an item still
/// exists, and an empty or partial cache cannot prove a deletion. Until the
/// integration step passes one to `PhoneShellModel(clock:store:restoreReader:)`,
/// restore is off: a stored stack is never offered, and the live stack is still
/// stored for the reader that will offer it.
public protocol ShellRestoreReader: Sendable {
    /// The read's answer, or nil when a read failed: nothing can be concluded,
    /// Home stays usable and the stored stack waits for `retryRestore()`.
    func read(_ request: ShellRestoreRequest) async -> ShellRestoreRead?
}

/// The envelope fields other slices own, as one mutable value: the shell keeps
/// the identity and the stored frames' routes itself
/// (`PhoneShellModel.changeEnvelope(_:)`). Sort, filter, browse and search-tab
/// names are the Browse and Search slices' own strings, bounded by Rust.
public struct ShellEnvelopeDraft: Hashable, Sendable {
    public var tab: ShellTab
    public var movieLibraryId: String?
    public var seriesLibraryId: String?
    public var browseLayout: ShellLayout
    public var collectionLayout: ShellLayout
    public var libraries: [ShellLibraryView]
    public var viewports: [ShellViewport]
    public var layoutVisits: [ShellLayoutVisit]
    public var searchQuery: String
    public var searchResultTab: String

    init(_ envelope: ShellEnvelope) {
        tab = envelope.tab
        movieLibraryId = envelope.movieLibraryId
        seriesLibraryId = envelope.seriesLibraryId
        browseLayout = envelope.browseLayout
        collectionLayout = envelope.collectionLayout
        libraries = envelope.libraries
        viewports = envelope.viewports
        layoutVisits = envelope.layoutVisits
        searchQuery = envelope.searchQuery
        searchResultTab = envelope.searchResultTab
    }

    func envelope(identity: ShellIdentity, frameRoutes: [ShellFrameRoute]) -> ShellEnvelope {
        ShellEnvelope(identity: identity, tab: tab, movieLibraryId: movieLibraryId, seriesLibraryId: seriesLibraryId,
                      frameRoutes: frameRoutes, browseLayout: browseLayout, collectionLayout: collectionLayout,
                      libraries: libraries, viewports: viewports, layoutVisits: layoutVisits,
                      searchQuery: searchQuery, searchResultTab: searchResultTab)
    }

    /// Android's `PhoneShellRestoreEnvelope` defaults: Movies, Posters for
    /// libraries, Wide for collections, an empty search on the Movies tab.
    static func fresh(_ identity: ShellIdentity) -> ShellEnvelope {
        ShellEnvelope(identity: identity, tab: .movies, movieLibraryId: nil, seriesLibraryId: nil, frameRoutes: [],
                      browseLayout: .posters, collectionLayout: .wide, libraries: [], viewports: [], layoutVisits: [],
                      searchQuery: "", searchResultTab: "Movies")
    }
}
