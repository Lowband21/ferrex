import FerrexPresentationCore

/// Where Browse hands a selection off: the shared navigation stack. Browse
/// captures `caller` when the user acts and passes it with the open, so Rust
/// drops an open whose frame is no longer on top (a late open after Back), and
/// passes the viewport it is leaving so Back returns to the same item.
@MainActor
public protocol BrowseNavigator: Sendable {
    /// The token for the frame Browse is drawn in.
    var caller: CallerToken { get }
    /// Opens the detail page for `route` above the frame `caller` names.
    func openDetail(_ route: BrowseDetailRoute, title: String?, caller: CallerToken, leaving anchor: ViewportAnchor?)
    /// Opens a collection's members (a Home row's See all) under Collections.
    func openCollection(_ collection: BrowseID, title: String?, caller: CallerToken, leaving anchor: ViewportAnchor?)
}

/// The shell's navigation handle as Browse's navigator: the one place Browse
/// touches `PhoneShellModel`, through its public entry points only. The
/// leaving viewport is noted with `noteAnchor(_:for:)`, so it crosses to Rust
/// inside the open itself (I6), never per scroll frame.
@MainActor
struct PhoneShellBrowseNavigator: BrowseNavigator {
    let shell: PhoneShellModel

    var caller: CallerToken { shell.view.caller }

    func openChannel(_ id: String, guide: ChannelGuideMemory, caller: CallerToken, leaving anchor: ViewportAnchor?) {
        guard shell.isCurrent(caller) else { return }
        guide.selectedID = id
        guide.revision &+= 1
        shell.noteAnchor(anchor, for: caller)
        shell.select(.channels)
    }

    func openDetail(_ route: BrowseDetailRoute, title: String?, caller: CallerToken, leaving anchor: ViewportAnchor?) {
        shell.noteAnchor(anchor, for: caller)
        shell.open(.detail(item: route.item), caller: caller, title: title)
    }

    func openCollection(_ collection: BrowseID, title: String?, caller: CallerToken, leaving anchor: ViewportAnchor?) {
        shell.noteAnchor(anchor, for: caller)
        shell.open(.collectionMembers(collection: collection.value), under: .collections, caller: caller, title: title)
    }
}
