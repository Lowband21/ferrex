import SwiftUI

/// The product client's root view; the app target presents only this.
///
/// Launch stays inert (no network, Keychain or audio session), because the
/// app also hosts FerrexClientTests. Live work starts from explicit owners.
public struct FerrexClientRoot: View {
    @State private var shell: PhoneShellModel

    public init() {
        self.init(shell: PhoneShellModel())
    }

    init(shell: PhoneShellModel) {
        _shell = State(initialValue: shell)
    }

    public var body: some View {
        SessionGate {
            PhoneShellView(model: shell)
        }
        .environment(shell)
        .tint(ShellPalette.accent)
        .preferredColorScheme(.dark)
    }
}
