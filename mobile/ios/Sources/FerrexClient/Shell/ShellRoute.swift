import FerrexPresentationCore

/// What the shell renders for the top frame. Each case is one slice's entry
/// view, so slices change their own file and never the shell's routing.
enum ShellRoute: Equatable {
    /// Home, Libraries and Search roots: `BrowseRoot` (Browse/).
    case browse(NavDestination)
    /// The Account root: `AccountRoot` (Settings/).
    case account
    /// A detail page: `DetailPage` (Detail/).
    case detail(ItemKey)
    /// A destination or surface no slice provides yet (Collections, Channels,
    /// collection members, settings pages): an explicit unavailable state.
    case unavailable(NavDestination)

    init(_ view: NavView) {
        self.init(frame: view.top)
    }

    /// The route of one frame, under the destination it shows (a view's
    /// destination is its top frame's); the edge swipe draws the frame below.
    init(frame: NavFrame) {
        switch frame.surface {
        case .root:
            switch frame.destination {
            case .home, .libraries, .search: self = .browse(frame.destination)
            case .account: self = .account
            case .collections, .channels: self = .unavailable(frame.destination)
            }
        case .detail(let item):
            self = .detail(item)
        case .collectionMembers, .search, .settings, .editor:
            self = .unavailable(frame.destination)
        }
    }
}
