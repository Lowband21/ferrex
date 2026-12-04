import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// An offline smoke probe. It exercises real Rust calls without dialing a server.
/// Controllers are main-actor owned; the binding lock is not an ordering policy.
@MainActor
public enum EngineeringProbe {
    public static func run() throws -> String {
        let selection = SelectionHandle()
        _ = selection.setContext(context: "engineering")
        let selected = selection.activate(key: "probe", ordered: ["probe"], toggle: true, range: false)
        let profile = try connectionProfile(input: "https://ferrex.example")
        _ = selection.clear()
        return "Rust presentation and connectivity loaded. \(selected.keys.count) selected; direct: \(profile.direct)."
    }
}
