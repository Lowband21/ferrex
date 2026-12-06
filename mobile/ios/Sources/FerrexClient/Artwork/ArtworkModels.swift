import CoreGraphics
import Foundation

// The artwork pipeline's values (report slice 8, parity rows IMG-01 and
// IMG-02). Artwork is resolved as Android resolves it: the image manifest
// (`POST /api/v1/images/manifest`, FlatBuffers, mobile/shared/schemas/image.fbs)
// names a content-addressed blob token for each (image id, category), and the
// blob is read from `GET /api/v1/images/blob/{token}` through the verified
// session's request seam.

/// The manifest's image categories (`ferrex.common.ImageCategory`). The server
/// prepares each at its own size: posters at 342 px wide, profiles at 185 px,
/// episode stills at 512 px and backdrops at their original size, unless a
/// backdrop asks for a sized tier (`ArtworkBackdropSize`).
enum ArtworkCategory: String, Hashable, Sendable, CaseIterable {
    case poster, backdrop, profile, episode

    /// The schema's byte.
    var wireValue: Int8 {
        switch self {
        case .poster: 0
        case .backdrop: 1
        case .profile: 2
        case .episode: 3
        }
    }

    /// Nil for a byte this client does not know (a newer server's category).
    init?(wireValue: Int8) {
        guard let category = Self.allCases.first(where: { $0.wireValue == wireValue }) else { return nil }
        self = category
    }
}

/// A backdrop's sized tiers (the server's `BackdropSize::{W300, W780, W1280}`,
/// Android `BackdropImageSize`). The FlatBuffers manifest's categories carry no
/// size, so a sized backdrop is asked for through the manifest's JSON leg.
enum ArtworkBackdropSize: Int, Hashable, Sendable, CaseIterable {
    case w300 = 300, w780 = 780, w1280 = 1_280

    /// The server's name for the tier, as the JSON manifest's `imz` carries it.
    var wireName: String { "W\(rawValue)" }

    /// The tier's part of a cache key (Android `BackdropImageSize.wireName`).
    var cacheName: String { "w\(rawValue)" }

    /// Nil for a name this client does not ask for.
    init?(wireName: String) {
        guard let size = Self.allCases.first(where: { $0.wireName == wireName }) else { return nil }
        self = size
    }

    /// The smallest tier at least `pixels` wide, else the largest (Android
    /// `BackdropImageSize.forWidth`).
    static func covering(_ pixels: CGFloat) -> ArtworkBackdropSize {
        allCases.first { pixels <= CGFloat($0.rawValue) } ?? .w1280
    }

    /// Browse and Home cards whose width is not known: Android's tier for
    /// catalog backdrops.
    static let card = ArtworkBackdropSize.w780
}

/// One piece of artwork: the server's image id, as a canonical lowercase
/// UUID, its category and, for a sized backdrop, its tier (Android
/// `ImageRequestKey`). The tier is part of the key, so each tier is resolved,
/// read and kept (in memory and on disk) on its own.
struct ArtworkKey: Hashable, Sendable, CustomStringConvertible {
    let iid: String
    let category: ArtworkCategory
    /// Nil reads the category as the FlatBuffers manifest names it (a
    /// backdrop at its original size); only backdrops carry a tier.
    let backdropSize: ArtworkBackdropSize?

    /// Nil unless `iid` is a UUID: anything else is never sent. A tier is kept
    /// for a backdrop only.
    init?(iid: String, category: ArtworkCategory, backdropSize: ArtworkBackdropSize? = nil) {
        guard let canonical = LibraryIdentity.canonical(iid) else { return nil }
        self.iid = canonical
        self.category = category
        self.backdropSize = category == .backdrop ? backdropSize : nil
    }

    /// A Browse or Home card's artwork. A backdrop is read at the sized tier
    /// that covers the card's own `pixelWidth` (Android's tier function, which
    /// Android feeds the screen's width instead), or at
    /// `ArtworkBackdropSize.card` when the width is not known.
    init?(_ key: BrowseImageKey, pixelWidth: CGFloat? = nil) {
        let category: ArtworkCategory = switch key.category {
        case .poster: .poster
        case .backdrop: .backdrop
        case .episode: .episode
        }
        self.init(iid: key.iid, category: category,
                  backdropSize: pixelWidth.map(ArtworkBackdropSize.covering) ?? .card)
    }

    /// A detail page's artwork: an episode's still is the manifest's episode
    /// category, and a backdrop is read unsized, as Android's detail pages read it.
    init?(_ ref: DetailImageRef) {
        let category: ArtworkCategory = switch ref.role {
        case .poster: .poster
        case .backdrop: .backdrop
        case .still: .episode
        case .profile: .profile
        }
        self.init(iid: ref.key, category: category)
    }

    /// Android `ImageRequestKey.cacheKey`: `<iid>-backdrop-w780` for a tier.
    var cacheKey: String { "\(iid)-\(category.rawValue)" + (backdropSize.map { "-" + $0.cacheName } ?? "") }

    var description: String { cacheKey }
}

/// What the manifest says about one key (Android `ManifestImageStatus`).
enum ArtworkManifestStatus: Hashable, Sendable {
    /// The blob to read: 64 lowercase hex digits, checked before it is used.
    case ready(token: String)
    /// The server is preparing the image; ask again after this delay.
    case pending(retryAfterMilliseconds: UInt64)
    /// The item has no such image, or the server could not prepare it.
    case failed(reason: String)
}

/// The image types the server sends (`image_validation.rs` sniffs a blob's
/// first bytes to name its `Content-Type`; uploaded artwork is always JPEG).
enum ArtworkFormat: String, Hashable, Sendable, CaseIterable {
    case jpeg, png, webp, avif, gif, bmp

    var mediaType: String { "image/" + rawValue }

    /// The format a `Content-Type` names, parameters ignored; nil for anything
    /// else, including the server's `application/octet-stream` fallback.
    init?(mediaType: String) {
        let essence = mediaType.split(separator: ";", maxSplits: 1).first.map(String.init) ?? ""
        let name = essence.trimmingCharacters(in: .whitespaces).lowercased()
        guard let format = Self.allCases.first(where: { $0.mediaType == name }) else { return nil }
        self = format
    }

    /// The format `data` starts with, by the same magic bytes the server checks.
    static func sniff(_ data: Data) -> ArtworkFormat? {
        let head = [UInt8](data.prefix(12))
        func matches(_ bytes: [UInt8], at offset: Int = 0) -> Bool {
            head.count >= offset + bytes.count && Array(head[offset..<(offset + bytes.count)]) == bytes
        }
        if matches([0xFF, 0xD8, 0xFF]) { return .jpeg }
        if matches([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) { return .png }
        if matches(Array("RIFF".utf8)) && matches(Array("WEBP".utf8), at: 8) { return .webp }
        if matches(Array("ftyp".utf8), at: 4) && (matches(Array("avif".utf8), at: 8) || matches(Array("avis".utf8), at: 8)) {
            return .avif
        }
        if matches(Array("GIF8".utf8)) { return .gif }
        if matches(Array("BM".utf8)) { return .bmp }
        return nil
    }
}

/// A blob that passed the transport's checks: inside its budget, of a type the
/// server sends, and starting with that type's magic bytes.
struct ArtworkBlob: Hashable, Sendable {
    let bytes: Data
    let format: ArtworkFormat
}

/// How much the pipeline reads, decodes and keeps.
struct ArtworkBudget: Hashable, Sendable {
    /// The largest blob read per category. A larger answer is refused once it
    /// has arrived; the session's seam refuses one over 32 MiB before
    /// downloading it (from its Content-Length), but `NativeRequest` carries
    /// no smaller per-request limit.
    var posterBytes: Int
    var profileBytes: Int
    var episodeBytes: Int
    var backdropBytes: Int
    /// The largest manifest answer read.
    var manifestBytes: Int
    /// Decoded pixels kept in memory, in bytes (rows times height).
    var memoryBytes: Int
    /// Blobs kept on disk, in bytes, for the signed-in account.
    var diskBytes: Int
    /// The most pixels a source image may have; larger ones are refused before decoding.
    var sourcePixels: Int

    static let standard = ArtworkBudget(posterBytes: 8 << 20, profileBytes: 4 << 20, episodeBytes: 8 << 20,
                                        backdropBytes: 24 << 20, manifestBytes: 1 << 20, memoryBytes: 64 << 20,
                                        diskBytes: 200 << 20, sourcePixels: 40_000_000)

    func blobBytes(for category: ArtworkCategory) -> Int {
        switch category {
        case .poster: posterBytes
        case .profile: profileBytes
        case .episode: episodeBytes
        case .backdrop: backdropBytes
        }
    }
}

/// Why artwork could not be read. Every failure shows the slot's placeholder.
enum ArtworkFailure: Error, Hashable, Sendable {
    /// No answer: the session was not ready, changed, or the server was unreachable.
    case unavailable(String)
    case http(status: Int)
    /// A 404, or the manifest's Failed status: the item has no such image.
    case missing(String)
    case oversized(bytes: Int, budget: Int)
    /// The answer's `Content-Type` is not an image type the server sends.
    case unsupportedType(String)
    /// The bytes are not the type the answer declared.
    case typeMismatch(declared: String, actual: String)
    /// The answer did not verify or decode.
    case invalid(String)

    /// Whether the manifest's failure leaves a cached copy usable (an outage),
    /// as Android serves its stale copy for these and not for 401, 403 or 404.
    var isOutage: Bool {
        switch self {
        case .unavailable: true
        case .http(let status): status == 408 || status == 429 || (500...599).contains(status)
        default: false
        }
    }

    var message: String {
        switch self {
        case .unavailable(let message), .missing(let message), .invalid(let message): message
        case .http(let status): "HTTP \(status)"
        case .oversized(let bytes, let budget): "Image of \(bytes) bytes is larger than its \(budget)-byte budget"
        case .unsupportedType(let type): "Unsupported image type \(type)"
        case .typeMismatch(let declared, let actual): "Image declared \(declared) but holds \(actual)"
        }
    }
}

/// The pixel size artwork is decoded to cover (aspect-fill), rounded up to
/// 64 px steps so nearby slot sizes share one decode.
struct ArtworkTarget: Hashable, Sendable {
    static let step = 64
    static let largest = 4_096

    let width: Int
    let height: Int

    init(width: Int, height: Int) {
        func bucket(_ value: Int) -> Int {
            let clamped = min(max(value, 1), Self.largest)
            return (clamped + Self.step - 1) / Self.step * Self.step
        }
        self.width = bucket(width)
        self.height = bucket(height)
    }

    /// A slot of `size` points at `scale` pixels per point.
    init(size: CGSize, scale: CGFloat) {
        func pixels(_ points: CGFloat) -> Int {
            let value = (points * max(scale, 1)).rounded(.up)
            return value.isFinite ? Int(min(value, CGFloat(Self.largest))) : 1
        }
        self.init(width: pixels(size.width), height: pixels(size.height))
    }

    /// Browse's cards carry no size: posters and profiles cover 600 × 900 px
    /// (a 200 pt grid poster at 3×), backdrops and stills 1280 × 720 px.
    static func browse(_ category: ArtworkCategory) -> ArtworkTarget {
        switch category {
        case .poster, .profile: ArtworkTarget(width: 600, height: 900)
        case .backdrop, .episode: ArtworkTarget(width: 1_280, height: 720)
        }
    }
}

enum ArtworkToken {
    /// The server's blob token: 64 lowercase hex digits (`ImageFileStore::is_valid_token`).
    /// Only such a token becomes a request path or a cache entry.
    static func isValid(_ token: String) -> Bool {
        let bytes = Array(token.utf8)
        return bytes.count == 64 && bytes.allSatisfy { (0x30...0x39).contains($0) || (0x61...0x66).contains($0) }
    }
}
