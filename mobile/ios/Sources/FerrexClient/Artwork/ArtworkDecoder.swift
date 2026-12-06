import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import FerrexDesign

/// Why bytes did not decode.
enum ArtworkDecodeError: Error, Hashable, Sendable {
    /// No image in the bytes, or not an image type.
    case unreadable
    /// ImageIO reports the image's data incomplete. It does not report every
    /// truncation (half a PNG decodes partially), so the transport also
    /// checks an answer's length.
    case incomplete
    /// The source has more pixels than the budget allows; nothing was decoded.
    case tooManyPixels(width: Int, height: Int)
}

/// Decoded pixels and whether they are the source's full resolution (so any
/// larger slot is served by them too).
struct ArtworkDecoded: Sendable {
    let image: FerrexDecodedImage
    let fullResolution: Bool

    /// Bytes the pixels hold.
    var cost: Int { image.cgImage.bytesPerRow * image.cgImage.height }
}

/// Decodes artwork off the main actor with ImageIO, downsampled while
/// decoding to the slot's pixel size, one image at a time (so a screenful of
/// large backdrops never decodes at once).
///
/// - The source's dimensions are read from its header first; one with more
///   than `maximumPixels` is refused before any pixel is decoded.
/// - The image is decoded to cover the target (aspect-fill) and never above
///   its own size, with its EXIF orientation applied, and decoded now, not on
///   first draw.
actor ArtworkDecoder {
    func decode(_ data: Data, covering target: ArtworkTarget, maximumPixels: Int) throws -> ArtworkDecoded {
        try Self.decode(data, covering: target, maximumPixels: maximumPixels)
    }

    nonisolated static func decode(_ data: Data, covering target: ArtworkTarget, maximumPixels: Int) throws -> ArtworkDecoded {
        let sourceOptions = [kCGImageSourceShouldCache: false] as CFDictionary
        guard !data.isEmpty, let source = CGImageSourceCreateWithData(data as CFData, sourceOptions),
              CGImageSourceGetCount(source) > 0 else { throw ArtworkDecodeError.unreadable }
        guard let type = CGImageSourceGetType(source).map({ $0 as String }),
              UTType(type)?.conforms(to: .image) == true else { throw ArtworkDecodeError.unreadable }
        guard CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete else { throw ArtworkDecodeError.incomplete }
        guard let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
              width > 0, height > 0 else { throw ArtworkDecodeError.unreadable }
        let (pixels, overflow) = width.multipliedReportingOverflow(by: height)
        guard !overflow, pixels <= maximumPixels else { throw ArtworkDecodeError.tooManyPixels(width: width, height: height) }
        // EXIF orientations 5 to 8 turn the image a quarter, swapping its axes.
        let orientation = (properties[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        let (shownWidth, shownHeight) = orientation >= 5 ? (height, width) : (width, height)
        let cover = max(Double(target.width) / Double(shownWidth), Double(target.height) / Double(shownHeight))
        let scale = min(cover, 1)
        // Rounded up, less a hair, so a scale that is exact on paper never overshoots by a pixel.
        let longest = max(1, Int((Double(max(shownWidth, shownHeight)) * scale - 1e-6).rounded(.up)))
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: longest,
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            throw ArtworkDecodeError.unreadable
        }
        return ArtworkDecoded(image: FerrexDecodedImage(cgImage: image), fullResolution: cover >= 1)
    }
}
