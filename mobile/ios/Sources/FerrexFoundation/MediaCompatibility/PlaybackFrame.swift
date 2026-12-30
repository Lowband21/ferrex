#if os(iOS)
import AVFoundation
import CoreImage
import CoreVideo
import Foundation
import ImageIO

/// One picture that was on the screen, and its place in the film. It is still the decoder's own memory: take from it
/// what is needed, away from the main actor, and let it go.
public struct PlaybackFrame: @unchecked Sendable, CustomDebugStringConvertible {
    public var debugDescription: String { "PlaybackFrame" }
    public let positionMS: UInt64
    private let pixels: CVPixelBuffer
    /// As the viewer saw it, whatever the shape of its pixels.
    private let shown: CGSize

    /// `film`: the size of the film, if only the player knows it. VLC has the decoder stretch it to whole blocks.
    public init(positionMS: UInt64, pixels: CVPixelBuffer, film: CGSize = .zero) {
        self.positionMS = positionMS
        self.pixels = pixels
        var shown = CVImageBufferGetDisplaySize(pixels)
        let width = Double(CVPixelBufferGetWidth(pixels)), height = Double(CVPixelBufferGetHeight(pixels))
        if film.width > width - 16, film.width <= width, film.height > height - 16, film.height <= height {
            shown.width *= film.width / width
            shown.height *= film.height / height
        }
        self.shown = shown
    }

    /// Behind everything else that wants the GPU, the film above all.
    private static let painter = CIContext(options: [.cacheIntermediates: false, .priorityRequestLow: true])
    private static let colors = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()

    /// Its width over its height.
    public var aspect: Double { shown.width > 0 && shown.height > 0 ? shown.width / shown.height : 0 }

    /// `width` by `height` points of it, each as red, green, blue and a byte that says nothing.
    public func points(width: Int, height: Int) -> [UInt8] {
        let area = CGRect(x: 0, y: 0, width: width, height: height)
        let image = image(filling: area.size)
        var points = [UInt8](repeating: 0, count: width * height * 4)
        points.withUnsafeMutableBytes { bytes in
            guard let start = bytes.baseAddress else { return }
            Self.painter.render(image, toBitmap: start, rowBytes: width * 4, bounds: area, format: .RGBA8,
                                colorSpace: Self.colors)
        }
        return points
    }

    /// The whole picture as a JPEG for an ordinary screen, at most `width` pixels across.
    public func picture(width: Int) -> Data? {
        guard shown.width >= 1, shown.height >= 1 else { return nil }
        let scale = min(1, Double(width) / shown.width)
        let area = CGRect(x: 0, y: 0, width: (shown.width * scale).rounded(), height: (shown.height * scale).rounded())
        guard area.width >= 1, area.height >= 1 else { return nil }
        let quality = CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String)
        return Self.painter.jpegRepresentation(of: image(filling: area.size).cropped(to: area), colorSpace: Self.colors,
                                               options: [quality: 0.85])
    }

    private func image(filling size: CGSize) -> CIImage {
        // Without the lines that only fill up a codec's last block.
        let clean = CVImageBufferGetCleanRect(pixels)
        let scale = CGAffineTransform(translationX: -clean.minX, y: -clean.minY)
            .concatenating(CGAffineTransform(scaleX: size.width / max(1, clean.width), y: size.height / max(1, clean.height)))
        return CIImage(cvPixelBuffer: pixels, options: [.toneMapHDRtoSDR: true])
            .cropped(to: clean).transformed(by: scale, highQualityDownsample: true)
    }
}

/// The pictures of one AVPlayer item, for as long as somebody may look back at them.
@MainActor
final class PrimaryScreen {
    let item: AVPlayerItem
    /// As the decoder makes them: AVPlayer has nothing to convert for it.
    let output = AVPlayerItemVideoOutput(pixelBufferAttributes: nil)
    /// Not before it is known what the item is.
    private(set) var trusted = false
    private var inspection: Task<Void, Never>?

    init(_ item: AVPlayerItem) {
        self.item = item
        item.add(output)
        inspection = Task { @MainActor [weak self] in
            while item.status == .unknown {
                do { try await Task.sleep(for: .milliseconds(200)) } catch { return }
            }
            for track in item.tracks.compactMap(\.assetTrack) where track.mediaType == .video {
                // Dolby Vision of its own kind leaves the decoder in colors that only the display puts right.
                let kinds = (try? await track.load(.formatDescriptions)) ?? []
                if kinds.contains(where: { CMFormatDescriptionGetMediaSubType($0) == kCMVideoCodecType_DolbyVisionHEVC }) { return }
            }
            if !Task.isCancelled { self?.trusted = true }
        }
    }

    func leave() {
        inspection?.cancel()
        item.remove(output)
        trusted = false
    }
}
#endif
