import Observation
import os

/// How the app looks right now: its colors and the picture behind its pages.
///
/// A view that reads either of them while its body runs is drawn again when it
/// changes. Any thread may read; the main actor changes it.
public final class FerrexLook: Observable, Sendable {
    public static let current = FerrexLook()

    private struct Shown {
        var palette = FerrexPalette.shipped
        var picture: FerrexDecodedImage?
    }

    private let shown = OSAllocatedUnfairLock(initialState: Shown())
    private let observers = ObservationRegistrar()

    public var palette: FerrexPalette {
        observers.access(self, keyPath: \.palette)
        return shown.withLock { $0.palette }
    }

    /// Fills the screen behind the pages; nil leaves them the canvas.
    public var picture: FerrexDecodedImage? {
        observers.access(self, keyPath: \.picture)
        return shown.withLock { $0.picture }
    }

    @MainActor public func show(_ palette: FerrexPalette) {
        guard shown.withLock({ $0.palette }) != palette else { return }
        observers.withMutation(of: self, keyPath: \.palette) { shown.withLock { $0.palette = palette } }
    }

    @MainActor public func show(picture: FerrexDecodedImage?) {
        guard shown.withLock({ $0.picture }) != picture else { return }
        observers.withMutation(of: self, keyPath: \.picture) { shown.withLock { $0.picture = picture } }
    }
}
