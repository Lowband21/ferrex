import SwiftUI
import ImageIO
import UniformTypeIdentifiers
import FerrexConnectFfi

extension ChannelCrop {
    init(_ source: HomeChannelArtwork) {
        self.init(x: source.x, y: source.y, width: source.width, height: source.height)
    }
}

/// Convert a pan and zoom in the preview to a source rectangle. The same
/// units survive across mismatched aspect ratios on phone, Home and TV.
struct ChannelFraming: Equatable {
    var zoom = 1.0
    var horizontal = 0.5
    var vertical = 0.5

    init() {}

    init(source: CGSize, ratio: CGFloat, saved: ChannelCrop) {
        guard source.height > 0, source.width > 0 else { return }
        let fit = crop(source, ratio: ratio)
        let fraction = min(Double(saved.width) / Double(fit.width), Double(saved.height) / Double(fit.height))
        zoom = min(5, max(1, 1 / max(0.01, fraction)))
        let visible = crop(source, ratio: ratio)
        func axis(_ start: UInt16, _ span: UInt16, _ target: UInt16) -> Double {
            guard target < 10000 else { return 0.5 }
            let center = Double(start) + Double(span) / 2
            return min(1, max(0, (center - Double(target) / 2) / Double(10000 - target)))
        }
        horizontal = axis(saved.x, saved.width, visible.width)
        vertical = axis(saved.y, saved.height, visible.height)
    }

    func crop(_ source: CGSize, ratio: CGFloat) -> ChannelCrop {
        guard source.width > 0, source.height > 0, ratio > 0 else {
            return ChannelCrop(x: 0, y: 0, width: 10000, height: 10000)
        }
        let aspect = source.width / source.height
        let scale = CGFloat(min(max(1, zoom), 5))
        let width = max(1, Int((10000 * min(1, ratio / aspect) / scale).rounded()))
        let height = max(1, Int((10000 * min(1, aspect / ratio) / scale).rounded()))
        func position(_ value: Double, _ length: Int) -> UInt16 {
            UInt16((Double(10000 - length) * min(1, max(0, value))).rounded())
        }
        return ChannelCrop(x: position(horizontal, width), y: position(vertical, height),
                           width: UInt16(width), height: UInt16(height))
    }

    func moved(_ offset: CGSize, from size: CGSize, crop: ChannelCrop) -> Self {
        func move(_ original: Double, _ translation: CGFloat, _ dimension: CGFloat, _ range: UInt16) -> Double {
            guard dimension > 0, range < 10000 else { return original }
            let distance = Double(translation / dimension) * Double(range) / Double(10000 - range)
            return min(1, max(0, original - distance))
        }
        var copy = self
        copy.horizontal = move(horizontal, offset.width, size.width, crop.width)
        copy.vertical = move(vertical, offset.height, size.height, crop.height)
        return copy
    }
}

/// Only the rendered JPEG pixels are eligible for staging. Discard source
/// metadata (including location) and apply the orientation before preview.
enum ChannelPhoto {
    nonisolated static func prepare(_ data: Data) throws -> Data {
        guard data.count <= 64 * 1024 * 1024,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let w = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let h = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
              w > 0, h > 0, w <= 32768, h <= 32768, w * h <= 64_000_000 else { throw ArtworkDecodeError.unreadable }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: min(2048, max(w, h)),
        ]
        let bytes = NSMutableData()
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
              let result = CGImageDestinationCreateWithData(bytes as CFMutableData, UTType.jpeg.identifier as CFString, 1, nil)
        else { throw ArtworkDecodeError.unreadable }
        CGImageDestinationAddImage(result, image, [kCGImageDestinationLossyCompressionQuality: 0.90] as CFDictionary)
        guard CGImageDestinationFinalize(result), bytes.length <= 8 * 1024 * 1024 else { throw ArtworkDecodeError.unreadable }
        return bytes as Data
    }
}
