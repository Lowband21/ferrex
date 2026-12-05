import Observation
import SwiftUI

/// What one artwork slot shows.
public enum FerrexArtworkPhase: Equatable, Sendable {
    /// No artwork: the item has none or the slot has no request.
    case missing(reason: String?)
    /// Waiting for the image source.
    case loading
    /// Decoded pixels; `stale` marks an offline copy.
    case loaded(FerrexDecodedImage, stale: Bool)
    /// The server is preparing the image.
    case pending(stale: Bool)
    /// Fetching or decoding failed.
    case failed(reason: String, stale: Bool)

    init(_ resolution: FerrexImageResolution) {
        switch resolution {
        case .ready(let image, let stale): self = .loaded(image, stale: stale)
        case .pending(let stale): self = .pending(stale: stale)
        case .failed(let reason, let stale): self = .failed(reason: reason, stale: stale)
        case .missing(let reason): self = .missing(reason: reason)
        }
    }

    /// The placeholder shown instead of pixels, or nil once loaded.
    public func placeholder(fallbackLabel: String) -> FerrexArtworkPlaceholder? {
        switch self {
        case .loaded: return nil
        case .loading: return FerrexArtworkPlaceholder(icon: nil, label: nil)
        case .missing(let reason): return FerrexArtworkPlaceholder(icon: .image, label: reason ?? fallbackLabel)
        case .pending(let stale): return FerrexArtworkPlaceholder(icon: .image, label: Self.offlinePrefix(stale) + "Image pending")
        case .failed(let reason, let stale): return FerrexArtworkPlaceholder(icon: .warning, label: Self.offlinePrefix(stale) + reason)
        }
    }

    /// The artwork's state as VoiceOver and cards report it (Android's
    /// artwork labels); empty while loading and when a current image shows.
    public var statusLabels: [String] {
        switch self {
        case .loaded(_, let stale): return stale ? ["Stale/offline"] : []
        case .loading: return []
        case .missing: return ["Missing artwork"]
        case .pending(let stale): return ["Pending"] + (stale ? ["Stale/offline"] : [])
        case .failed(_, let stale): return ["Failed"] + (stale ? ["Stale/offline"] : [])
        }
    }

    private static func offlinePrefix(_ stale: Bool) -> String {
        stale ? "Offline image. " : ""
    }

    /// Whether the slot shows pixels or a placeholder with copy (not a plain fill).
    var showsSomething: Bool {
        switch self {
        case .loading, .missing(reason: nil): false
        case .loaded, .pending, .failed, .missing: true
        }
    }
}

/// A placeholder's icon and copy; both nil while loading (a plain fill).
public struct FerrexArtworkPlaceholder: Equatable, Sendable {
    public let icon: FerrexIcon?
    public let label: String?
}

/// One artwork slot's state: loads its request from an image source and
/// ignores results for a request it no longer shows.
@MainActor
@Observable
public final class FerrexArtworkModel {
    public private(set) var request: FerrexArtworkRequest?
    public private(set) var phase: FerrexArtworkPhase
    @ObservationIgnored private var generation: UInt64 = 0
    /// The scope of the source `phase` came from.
    @ObservationIgnored private var scope: AnyHashable?

    public init(request: FerrexArtworkRequest? = nil) {
        self.request = request
        phase = request == nil ? .missing(reason: nil) : .loading
    }

    /// Shows `request`, resolving it from `source`. A current, non-stale image
    /// for the same request from a source with the same scope is kept; a
    /// result that arrives after another `load` (or after cancellation) is dropped.
    public func load(_ request: FerrexArtworkRequest?, from source: any FerrexImageSource) async {
        if request != nil, request == self.request, scope == source.scope, case .loaded(_, stale: false) = phase {
            return
        }
        await resolve(request, from: source)
    }

    /// Resolves `request` again even if it is showing (for example after the
    /// image layer reports new artwork).
    public func reload(_ request: FerrexArtworkRequest?, from source: any FerrexImageSource) async {
        await resolve(request, from: source)
    }

    private func resolve(_ request: FerrexArtworkRequest?, from source: any FerrexImageSource) async {
        generation &+= 1
        let current = generation
        let sourceScope = source.scope
        // What is shown stays while the source answers again (a stale offline
        // copy, a placeholder); a different request or another account's
        // source clears it at once.
        let keepsShown = request == self.request && sourceScope == scope && phase.showsSomething
        self.request = request
        scope = sourceScope
        guard let request else {
            phase = .missing(reason: nil)
            return
        }
        if !keepsShown { phase = .loading }
        let resolution = await source.resolve(request)
        guard current == generation, !Task.isCancelled else { return }
        phase = FerrexArtworkPhase(resolution)
    }
}
