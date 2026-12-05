import SwiftUI
import AVKit
import FerrexFoundation

@MainActor
@Observable
final class EngineeringModel {
    let owner = NativeAuthorityOwner(cacheDirectory: URL.cachesDirectory.appendingPathComponent("FerrexEngineering"))
    var revision = 0
    var error: String?
    init() { owner.onChange = { [weak self] in self?.revision += 1 } }
    func run(_ work: @escaping @MainActor () async throws -> Void) {
        error = nil
        Task { @MainActor in
            do { try await work() }
            catch { self.error = "Could not complete the operation. Retry after checking the connection or sign in again." }
        }
    }
}

@main
struct FerrexEngineeringApp: App {
    @State private var model = EngineeringModel()
    @State private var server = ""
    @State private var username = ""
    @State private var password = ""
    var body: some Scene {
        WindowGroup {
            let _ = model.revision
            NavigationStack {
                Form {
                    Section("Connection") {
                        SecureField("Server URL or connection link", text: $server)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                        Button("Connect / verify saved session") {
                            let input = server
                            model.run {
                                if input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                    try await model.owner.reconnect()
                                } else { try await model.owner.connect(input: input) }
                            }
                        }
                        Text(model.owner.status)
                    }
                    Section("Account") {
                        TextField("Username", text: $username).textInputAutocapitalization(.never).autocorrectionDisabled()
                        SecureField("Password", text: $password)
                        Button("Sign in") {
                            let supplied = password
                            let account = username
                            password = ""
                            model.run { try await model.owner.login(username: account, password: supplied) }
                        }
                        Button("Sign out") { model.run { try await model.owner.logout() } }
                    }
                    Section("Engineering playback") {
                        Button("Browse movies") { model.run { try await model.owner.browse() } }
                            .disabled(!model.owner.canBrowse)
                        ForEach(model.owner.items) { item in
                            Button(item.title) { model.run { try await model.owner.play(item) } }
                        }
                        VideoPlayer(player: model.owner.player).frame(height: 220)
                        HStack {
                            Button("Pause") { model.owner.pause() }
                            Button("Resume") { model.owner.resume() }
                        }
                        if let value = model.owner.observation {
                            Text("Observed: \(Double(value.positionUS) / 1_000_000, specifier: "%.2f") s · \(value.playing ? "playing" : "paused")")
                        }
                        Text("Foreground playback only. Resume checkpoints use observed player time and are isolated by account and server.")
                            .font(.footnote)
                    }
                    if let error = model.error { Text(error).foregroundStyle(.red) }
                }
                .navigationTitle("Ferrex Engineering")
                .onDisappear { model.owner.stop() }
                .task {
                    do { try model.owner.start() }
                    catch { model.error = "Secure storage is unavailable. Identity was not replaced." }
                }
            }
        }
    }
}
