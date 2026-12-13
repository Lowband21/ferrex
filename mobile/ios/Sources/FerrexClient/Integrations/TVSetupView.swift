import SwiftUI
import FerrexFoundation

struct TVSetupView: View {
    let model: TVSetupModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Form {
            LabeledContent("Server", value: SessionServerLabel.text(for: model.grant.server))
            switch model.step {
            case .confirm:
                Section {
                    Text("Send this server’s connection details to the TV? They can include private network addresses.")
                    Button("Send connection to TV") { model.confirm() }
                } footer: {
                    Text("Only continue if you scanned the code on a TV you control. You’ll review any new sign-in separately.")
                }
            case .sending: ProgressView("Sending connection…")
            case .connecting: ProgressView("The TV is connecting…")
            case .signedIn: Label("The TV is signed in.", systemImage: "checkmark.circle")
            case .expired: Text("This setup expired. Scan the current code on your TV.")
            case .failed: Text("Setup could not be confirmed. Check the TV and scan its current code.")
            case .closed: EmptyView()
            }
        }
        .privacySensitive()
        .navigationTitle("Set up a TV")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Close") { model.cancel(); dismiss() }
            }
        }
        .task {
            while !Task.isCancelled {
                model.tick()
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
            }
        }
    }
}
