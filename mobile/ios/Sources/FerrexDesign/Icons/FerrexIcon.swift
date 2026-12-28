import SwiftUI

/// The client's icon set. The cases follow the Android app's `BrowseIcon`
/// names, expressed as SF Symbols so they scale with Dynamic Type, match iOS
/// and render crisply; the extra cases cover states the components show.
/// Icons stand in for text, so every control using one carries a label.
public enum FerrexIcon: String, CaseIterable, Sendable {
    case home, browse, search, collections, image, menu, close, channels, account
    case back, backToTop, check, down, wideLayout, posterLayout, sortFilter, status, refresh, more
    case play, details, forward, clear, watched, inProgress, warning, error, offline, empty, nowPlaying, settings

    /// The SF Symbol name.
    public var systemName: String {
        switch self {
        case .home: "house"
        case .browse: "books.vertical"
        case .search: "magnifyingglass"
        case .collections: "square.stack"
        case .image: "photo"
        case .menu: "line.3.horizontal"
        case .close: "xmark"
        case .channels: "play.tv"
        case .account: "person.crop.circle"
        case .back: "chevron.backward"
        case .backToTop: "arrow.up.to.line"
        case .check: "checkmark"
        case .down: "chevron.down"
        case .wideLayout: "rectangle.grid.1x2"
        case .posterLayout: "square.grid.2x2"
        case .sortFilter: "line.3.horizontal.decrease"
        case .status: "info.circle"
        case .refresh: "arrow.clockwise"
        case .more: "ellipsis"
        case .play: "play.fill"
        case .details: "info.circle"
        case .forward: "chevron.forward"
        case .clear: "xmark.circle.fill"
        case .watched: "checkmark.circle.fill"
        case .inProgress: "circle.lefthalf.filled"
        case .warning: "exclamationmark.triangle"
        case .error: "exclamationmark.octagon"
        case .offline: "wifi.slash"
        case .empty: "tray"
        case .nowPlaying: "waveform"
        case .settings: "gearshape"
        }
    }
}

extension Image {
    /// An icon from the client set.
    public init(ferrexIcon icon: FerrexIcon) {
        self.init(systemName: icon.systemName)
    }
}
