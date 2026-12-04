import SwiftUI
import FerrexFoundation

@main
struct FerrexEngineeringApp: App {
    @State private var result = "Ready"
    var body: some Scene {
        WindowGroup {
            VStack(spacing: 20) {
                Text("Ferrex Engineering").font(.title)
                Text(result).textSelection(.enabled)
                Button("Run shared-layer probe") {
                    do { result = try EngineeringProbe.run() }
                    catch { result = "Shared-layer probe failed" }
                }
            }.padding()
        }
    }
}
