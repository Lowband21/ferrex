import SwiftUI
import FerrexPresentationCore

/// The Home, Libraries (Browse) and Search roots.
///
/// Browse reads a `BrowseStore` from the environment: the composition
/// (`ClientAppModel`) creates it over the composition's `LibraryCatalog`,
/// `BrowseImageSource` and friends, binds it to the session's ready authority
/// and injects it. The live composition has no catalog until the client data
/// layer exists (slice 8, after U4's DTO decision), so no store is injected and
/// each root shows the explicit unavailable state; only the development
/// composition, launched explicitly, shows its fixture library. Selections hand
/// off to detail pages through `PhoneShellModel` (read from the environment)
/// as typed `BrowseDetailRoute`s.
struct BrowseRoot: View {
    let destination: NavDestination
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    var body: some View {
        if let store, let shell {
            let navigator = PhoneShellBrowseNavigator(shell: shell)
            switch destination {
            case .home:
                if let home = store.home {
                    HomeScreen(store: store, model: home, navigator: navigator)
                } else {
                    UnavailableSurface(destination)
                }
            case .libraries:
                LibraryScreen(store: store, navigator: navigator)
            case .search:
                if let search = store.search {
                    MediaSearchScreen(store: store, model: search, navigator: navigator)
                } else {
                    UnavailableSurface(destination)
                }
            default:
                UnavailableSurface(destination)
            }
        } else {
            UnavailableSurface(destination)
        }
    }
}
