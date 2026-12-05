import SwiftUI
import UIKit

/// Resolves detail artwork.
///
/// Seam: the client image pipeline (slice 8: authorized image reads through
/// `NativeSession.send(_:)`, bounded memory and disk caches). Returning nil
/// shows the placeholder; it is never an error state.
@MainActor
protocol DetailImageSource: AnyObject, Sendable {
    /// The image for `ref` at about `size` points and `scale`, or nil.
    func image(for ref: DetailImageRef, size: CGSize, scale: CGFloat) async -> UIImage?
}

/// What the composition (`ClientAppModel`) supplies for detail pages:
/// `.environment(\.ferrexDetail, DetailEnvironment(services: ..., images: ...))`
/// above the shell. Without it, `DetailPage` shows the explicit unavailable
/// state; the live composition supplies none until the data layer exists (U4,
/// slice 8), so nothing fake is ever presented.
@MainActor
final class DetailEnvironment {
    let services: DetailServices
    let images: (any DetailImageSource)?

    init(services: DetailServices, images: (any DetailImageSource)?) {
        self.services = services
        self.images = images
    }
}

private struct DetailEnvironmentKey: EnvironmentKey {
    static let defaultValue: DetailEnvironment? = nil
}

extension EnvironmentValues {
    /// The detail slice's dependencies; nil until integration provides them.
    var ferrexDetail: DetailEnvironment? {
        get { self[DetailEnvironmentKey.self] }
        set { self[DetailEnvironmentKey.self] = newValue }
    }
}
