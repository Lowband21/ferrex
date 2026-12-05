import SwiftUI

/// The product client's root view; the app target presents only this.
///
/// Launch stays inert (no network, Keychain or audio session), because the
/// app also hosts FerrexClientTests: the shell is unbound until the Session
/// slice follows a ready session, and an unbound shell reads and writes nothing.
public struct FerrexClientRoot: View {
    @State private var shell: PhoneShellModel
    @Environment(\.scenePhase) private var scenePhase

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
        .onChange(of: scenePhase) { _, phase in
            // Android saves at onSaveInstanceState; iOS can end a suspended app
            // without notice, so the shell saves whenever the scene leaves the foreground.
            if phase != .active { shell.saveState() }
        }
    }
}
