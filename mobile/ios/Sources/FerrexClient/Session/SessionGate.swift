import SwiftUI

/// What the root shows before and after sign-in; the shell is its content.
///
/// Session slice seam: until it lands, navigation is never bound to an account
/// (`Bind(nil)`), so the gate shows the shell unbound. The live gate wraps the
/// public `connect`/`login`/`logout`/`start`/`stop` of `NativeAuthorityOwner`
/// behind a protocol with fakes, and binds the shell once typed session state
/// exists (U2). Device-bound sign-in replaces password sign-in (U3). Simulator
/// Keychain access needs the simulator signing that ios-close-native-acceptance
/// is landing; client tests never touch the Keychain before then.
struct SessionGate<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
    }
}
