import SwiftUI
import FerrexPresentationCore

/// The Home, Libraries (Browse) and Search roots.
///
/// Browse slice seam: skeletons on protocol-typed fakes declared in this
/// directory until the client data layer lands (U2 typed session and
/// authorized requests, U4 DTO decision, then library sync and images).
/// Cards open detail pages with `PhoneShellModel.open(.detail(item:))`, read
/// from the environment.
struct BrowseRoot: View {
    let destination: NavDestination

    var body: some View {
        UnavailableSurface(destination)
    }
}
