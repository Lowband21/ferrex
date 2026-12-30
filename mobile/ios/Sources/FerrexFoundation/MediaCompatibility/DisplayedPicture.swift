#if os(iOS)
import AVFoundation
import ObjectiveC

/// The picture that VLCKit gave to its display layer last.
///
/// VLCKit has no way to it that leaves the screen alone: for a snapshot it draws one picture without its subtitles. So
/// the layer that it has made for itself is told to remember what it gets. Nothing else about the layer changes. Should
/// VLCKit use another one some day, there is only no picture to look back at.
final class DisplayedPicture: @unchecked Sendable {
    private(set) weak var layer: AVSampleBufferDisplayLayer?
    private let lock = NSLock()
    private var pixels: CVPixelBuffer?
    private var over = false

    var current: CVPixelBuffer? { lock.withLock { pixels } }

    /// VLCKit puts it into a view of its own, some way below the one it was given.
    @MainActor
    static func layer(in root: CALayer) -> AVSampleBufferDisplayLayer? {
        if let found = root as? AVSampleBufferDisplayLayer { return found }
        for child in root.sublayers ?? [] {
            if let found = layer(in: child) { return found }
        }
        return nil
    }

    @MainActor
    init?(of layer: AVSampleBufferDisplayLayer) {
        // Its new class may not need any more room than this one has.
        guard class_getInstanceSize(RememberingLayer.self) == class_getInstanceSize(AVSampleBufferDisplayLayer.self),
              layer is RememberingLayer || object_getClass(layer) == AVSampleBufferDisplayLayer.self else { return nil }
        self.layer = layer
        // VLCKit holds the same lock for every picture, on a thread of its own.
        objc_sync_enter(layer)
        defer { objc_sync_exit(layer) }
        objc_setAssociatedObject(layer, RememberingLayer.key, self, .OBJC_ASSOCIATION_RETAIN)
        if !(layer is RememberingLayer) { object_setClass(layer, RememberingLayer.self) }
    }

    /// The decoder is gone. A picture that is still on its way is not kept.
    func forget() {
        lock.withLock {
            over = true
            pixels = nil
        }
    }

    fileprivate func show(_ sample: CMSampleBuffer) {
        guard let next = CMSampleBufferGetImageBuffer(sample) else { return }
        lock.withLock { if !over { pixels = next } }
    }
}

private final class RememberingLayer: AVSampleBufferDisplayLayer {
    /// Only its address counts.
    nonisolated(unsafe) static let key = UnsafeRawPointer(UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1))

    override func enqueue(_ sampleBuffer: CMSampleBuffer) {
        super.enqueue(sampleBuffer)
        (objc_getAssociatedObject(self, Self.key) as? DisplayedPicture)?.show(sampleBuffer)
    }
}
#endif
