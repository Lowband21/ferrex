import CoreGraphics
import SwiftUI

/// The kind of artwork, which fixes its frame and how the image fills it
/// (Android `MediaArtTreatment`): posters and profiles show the whole image,
/// backdrops and stills fill their frame and crop at the centre.
public enum FerrexArtworkKind: Hashable, Sendable {
    case poster, profile, backdrop, still

    /// Width over height.
    public var aspectRatio: CGFloat {
        switch self {
        case .poster, .profile: FerrexPosterMetrics.aspectRatio
        case .backdrop, .still: FerrexPosterMetrics.backdropAspectRatio
        }
    }

    /// Whether the image fills its frame (cropping) instead of fitting inside it.
    public var fillsFrame: Bool {
        switch self {
        case .poster, .profile: false
        case .backdrop, .still: true
        }
    }
}

/// One piece of artwork to show. `key` is the image layer's stable cache key
/// for it (Android's `ImageRequestKey.cacheKey`); the design system never
/// interprets it.
public struct FerrexArtworkRequest: Hashable, Sendable {
    public let key: String
    public let kind: FerrexArtworkKind

    public init(key: String, kind: FerrexArtworkKind) {
        self.key = key
        self.kind = kind
    }
}

/// Decoded, immutable pixels. `CGImage` is immutable and safe to share
/// between threads, which is what the unchecked conformance asserts.
public struct FerrexDecodedImage: Equatable, @unchecked Sendable {
    public let cgImage: CGImage
    /// Pixels per point.
    public let scale: CGFloat

    public init(cgImage: CGImage, scale: CGFloat = 1) {
        self.cgImage = cgImage
        self.scale = scale
    }

    public static func == (lhs: FerrexDecodedImage, rhs: FerrexDecodedImage) -> Bool {
        lhs.cgImage === rhs.cgImage && lhs.scale == rhs.scale
    }
}

/// What the image layer knows about one request (Android `ImageResolution`).
public enum FerrexImageResolution: Equatable, Sendable {
    /// Decoded pixels. `stale` marks an offline copy kept from an earlier session.
    case ready(FerrexDecodedImage, stale: Bool)
    /// The server is still preparing the image; the image layer retries.
    case pending(stale: Bool)
    /// Fetching or decoding failed, with the reason to show.
    case failed(reason: String, stale: Bool)
    /// The item has no such artwork, with the reason to show (or nil for the
    /// card's own fallback copy).
    case missing(reason: String?)
}

/// Where artwork comes from. The client data layer (parity rows IMG-01 and
/// IMG-02: manifest resolution, the authorized blob route, bounded caches,
/// visible-window demand and retry) implements it and installs it with
/// `.ferrexTheme(imageSource:)`. It must never use `URLSession.shared` or
/// `AsyncImage`, and must never return another account's images.
public protocol FerrexImageSource: Sendable {
    /// Whose images this source returns: a source scoped to a server and
    /// account answers a different value for each, so artwork resolves again
    /// (and never keeps another account's pixels) when the source changes.
    /// Defaults to the source's type.
    var scope: AnyHashable { get }
    /// Resolves one request. Called when artwork appears and again when its
    /// request or the source's `scope` changes; cancellation means the artwork
    /// left the screen.
    func resolve(_ request: FerrexArtworkRequest) async -> FerrexImageResolution
}

extension FerrexImageSource {
    public var scope: AnyHashable { AnyHashable(ObjectIdentifier(Self.self)) }
}

/// What an artwork slot's loading task is keyed on: the request and the
/// source's scope, so either changing resolves again.
struct FerrexArtworkTaskKey: Hashable {
    let request: FerrexArtworkRequest?
    let scope: AnyHashable

    init(_ request: FerrexArtworkRequest?, _ source: any FerrexImageSource) {
        self.request = request
        scope = source.scope
    }
}

/// The explicit seam until the client data layer lands: every request
/// resolves as missing with Android's copy for a client without an image
/// loader ("Images unavailable"). It does no work.
public struct FerrexNoImageSource: FerrexImageSource {
    public static let reason = "Images unavailable"

    public init() {}

    public func resolve(_ request: FerrexArtworkRequest) async -> FerrexImageResolution {
        .missing(reason: Self.reason)
    }
}

private struct FerrexImageSourceKey: EnvironmentKey {
    static let defaultValue: any FerrexImageSource = FerrexNoImageSource()
}

extension EnvironmentValues {
    /// The artwork source views below use; `FerrexNoImageSource` by default.
    public var ferrexImageSource: any FerrexImageSource {
        get { self[FerrexImageSourceKey.self] }
        set { self[FerrexImageSourceKey.self] = newValue }
    }
}
