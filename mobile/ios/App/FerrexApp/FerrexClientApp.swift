import SwiftUI
import FerrexClient

@main
struct FerrexClientApp: App {
    @UIApplicationDelegateAdaptor(FerrexClientDelegate.self) private var delegate

    var body: some Scene {
        WindowGroup {
            FerrexClientRoot()
        }
    }
}
