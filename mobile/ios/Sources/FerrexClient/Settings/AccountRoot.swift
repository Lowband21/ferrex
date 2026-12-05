import SwiftUI

/// The Account destination root: account, server, settings and about,
/// including the VLCKit LGPL notices.
///
/// Settings slice seam: account and recovery actions wait on typed session
/// state and authorized requests (U2); diagnostics export waits on the
/// redacting logger (U23).
struct AccountRoot: View {
    var body: some View {
        UnavailableSurface(.account)
    }
}
