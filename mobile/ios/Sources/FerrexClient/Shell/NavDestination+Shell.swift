import FerrexPresentationCore

extension NavDestination {
    /// The phone's destinations in Android's `PhoneShellDestination` order.
    static let phoneOrder: [NavDestination] = [.home, .libraries, .search, .collections, .channels, .account]

    /// The shell's name for the destination (Android `shellLabel`).
    var shellTitle: String {
        switch self {
        case .home: "Home"
        case .libraries: "Browse"
        case .search: "Search"
        case .collections: "Collections"
        case .channels: "Channels"
        case .account: "Account"
        }
    }

    /// The destination's SF Symbol.
    var shellSymbol: String {
        switch self {
        case .home: "house"
        case .libraries: "square.grid.2x2"
        case .search: "magnifyingglass"
        case .collections: "square.stack"
        case .channels: "dot.radiowaves.left.and.right"
        case .account: "person.crop.circle"
        }
    }
}
