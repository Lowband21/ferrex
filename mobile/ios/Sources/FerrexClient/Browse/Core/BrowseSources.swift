import UIKit
import FerrexPresentationCore

// The data Browse renders comes only through these protocols. The client data
// layer (report slice 8) implements them over the session's request seam:
// `LiveLibraryCatalog` from library sync today; prepared indices, Home, Search
// and the image pipeline in later changes. Tests and the development
// composition use fixture implementations. Every method runs on the main actor,
// as `NativeSession` does, and is called only while a `BrowseStore` is bound to
// an authority: answers that arrive after the binding changed are dropped.

/// Libraries, their cache status and server-prepared orders (LIB-01, -04, -10).
@MainActor
public protocol LibraryCatalog: AnyObject, Sendable {
    /// The permitted libraries in the source's order, with the cache status.
    func libraries() async -> LibraryCatalogSnapshot
    /// The server's order for `query` in `library`. The server sorts and
    /// filters; Browse renders the returned cards in the returned order.
    func query(_ query: LibraryBrowseQuery, in library: BrowseLibrary) async -> LibraryQueryResponse
    /// Retry the library sync (Retry in the status and recovery surfaces).
    func retrySync(_ library: BrowseLibrary?) async
}

/// The server's Home for the bound account (HOME-01, -02, -04, -11).
@MainActor
public protocol HomeFeed: AnyObject, Sendable {
    func home() async -> HomeFeedOutcome
}

/// Text search and Discover for the bound account (SRCH-01, -02, -04, -05).
@MainActor
public protocol SearchService: AnyObject, Sendable {
    /// One page of results. The answer echoes the query it answers.
    func search(_ request: MediaSearchRequest) async -> MediaSearchOutcome
    /// One terminal Discover run for `text`; called only on an explicit Discover.
    func discover(_ text: String) async -> MediaSearchOutcome
    /// Apply plain text to a verified review in the same session.
    func followUp(_ text: String, review: UUID, instruction: String) async -> MediaSearchOutcome
    /// Whether the server offers Discover; without it, Search offers none.
    var supportsDiscovery: Bool { get }
    /// A capability read only. It never submits text or starts a run.
    func prepareDiscovery() async
}

extension SearchService {
    public func prepareDiscovery() async {}
    public func followUp(_ text: String, review: UUID, instruction: String) async -> MediaSearchOutcome {
        .failure(MediaSearchFailure(query: text, kind: .server, message: "This review is no longer available.", retryable: false))
    }
}

/// The player owner (report slice 10): Play from a Browse card. With none
/// injected, cards offer no Play, as Android's cards without `onPlay`.
@MainActor
public protocol BrowsePlaybackLauncher: AnyObject, Sendable {
    func play(_ request: BrowsePlayRequest, caller: CallerToken) async
}

/// Artwork for cards and rows. The real pipeline (bounded caches, the
/// authorized request seam) is slice 8; nil draws the fallback.
@MainActor
public protocol BrowseImageSource: AnyObject, Sendable {
    func image(for key: BrowseImageKey) async -> UIImage?
    /// `key` for a card `pixelWidth` pixels wide: the live source reads a
    /// backdrop at the smallest sized tier that covers it.
    func image(for key: BrowseImageKey, pixelWidth: CGFloat) async -> UIImage?
}

extension BrowseImageSource {
    /// Sources that serve one size ignore the card's width.
    public func image(for key: BrowseImageKey, pixelWidth: CGFloat) async -> UIImage? {
        await image(for: key)
    }
}

/// Library recovery the host executes (LIB-11): cache clearing, server and
/// connection changes and diagnostics belong to other owners. Browse offers
/// only the actions this returns; with none injected it offers Retry sync alone.
@MainActor
public protocol BrowseRecoveryActions: AnyObject, Sendable {
    func actions(for library: BrowseLibrary?) -> [LibraryRecoveryAction]
    func perform(_ action: LibraryRecoveryAction, library: BrowseLibrary?) async
}
