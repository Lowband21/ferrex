import SwiftUI
import AVKit
import UIKit
import FerrexFoundation

@MainActor
@Observable
final class EngineeringModel {
    let owner: NativeAuthorityOwner
    var revision = 0
    var error: String?
    var probe: String?
    var hostRequest: NativeHostRequest?
    init() {
        owner = NativeAuthorityOwner(
            identity: NativeClientIdentity(keychainService: NativeClientIdentity.engineering.keychainService,
                                           selectionKey: NativeClientIdentity.engineering.selectionKey,
                                           deviceName: UIDevice.current.name,
                                           capabilities: NativeClientIdentity.phoneCapabilities),
            cacheDirectory: URL.cachesDirectory.appendingPathComponent("FerrexEngineering"))
        owner.onChange = { [weak self] in self?.revision += 1 }
        owner.onHostRequest = { [weak self] request in self?.hostRequest = request }
    }
    func run(_ work: @escaping @MainActor () async throws -> Void) {
        error = nil
        Task { @MainActor in
            do { try await work() }
            catch { self.error = Self.describe(error) }
        }
    }

    /// Exercises the public request seam with typed decoding.
    func probeAccount() {
        run {
            let response = try await self.owner.send(NativeRequest(path: "api/v1/users/me"))
            struct Me: Decodable { let id: String; let username: String? }
            let me = try response.requireSuccess().decodeEnvelope(Me.self)
            self.probe = "Request seam: HTTP \(response.status), account \(me.username ?? me.id)"
        }
    }

    /// Exercises the public WebSocket seam on the remote channel, which the
    /// server opens only for a device-bound session.
    func probeRemoteSocket() {
        run {
            let socket = try self.owner.openWebSocket(NativeWebSocketRequest(path: "api/v1/remote"))
            defer { socket.close() }
            do {
                try await socket.ping()
                self.probe = "Remote socket: open"
            } catch NativeRequestError.rejected(let status) {
                self.probe = "Remote socket: upgrade refused (HTTP \(status))"
            }
        }
    }

    func sendToTV(_ invite: String) {
        run {
            let update = try await self.owner.sendToTV(invite: invite) { _ in self.probe = "TV setup: connecting" }
            switch update {
            case .signIn?: self.probe = "TV setup: the TV is asking to sign in"
            case .signedIn?: self.probe = "TV setup: the TV is signed in"
            case .failed(let message)?: self.probe = "TV setup failed: \(message)"
            case .connecting?, nil: self.probe = "TV setup: the TV stopped answering"
            }
        }
    }

    static func describe(_ error: any Error) -> String {
        switch error {
        case NativeSignInFailure.refused(let status): return "Sign-in refused (HTTP \(status))."
        case NativeSignInFailure.accountMismatch: return "The server answered for another account. Nothing changed."
        case let failure as NativeSessionFailure: return "Session unavailable: \(stateText(.failed(failure)))"
        case let failure as NativeRequestError: return "Request failed: \(failure)"
        default: return "Could not complete the operation. Retry after checking the connection or sign in again."
        }
    }

    static func stateText(_ state: NativeSessionState) -> String {
        switch state {
        case .noServer: return "Choose a server"
        case .idle: return "Not connected"
        case .connecting: return "Connecting…"
        case .signedOut: return "Signed out"
        case .authenticating: return "Signing in…"
        case .ready(let identity):
            return "Ready · account \(identity.account.prefix(8)) · device \(identity.deviceSessionID.uuidString.prefix(8))"
        case .expired: return "Sign-in expired"
        case .failed(let failure):
            switch failure {
            case .connection(let reason): return "Cannot connect (\(reason))"
            case .networkUnavailable: return "Network unavailable"
            case .localNetworkDenied: return "Local Network access is denied"
            case .proxyChanged: return "Proxy changed; reconnect to verify"
            case .backgrounded: return "Paused while in the background"
            case .secureStorageUnavailable: return "Secure storage unavailable; retry after unlocking"
            case .unavailable(_, let cause, _, _): return "Server unavailable (\(cause))"
            case .accessRejected: return "Content access refused"
            case .clockMismatch: return "Server clock mismatch"
            }
        }
    }
}

@main
struct FerrexEngineeringApp: App {
    @State private var model = EngineeringModel()
    @State private var server = ""
    @State private var username = ""
    @State private var password = ""
    @State private var invite = ""
    var body: some Scene {
        WindowGroup {
            let _ = model.revision
            let session = model.owner.session
            NavigationStack {
                Form {
                    Section("Connection") {
                        SecureField("Server URL or connection link", text: $server)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                        Button("Connect / verify saved session") {
                            let input = server
                            model.hostRequest = nil
                            model.run {
                                if input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                    try await model.owner.reconnect()
                                } else { try await model.owner.connect(input: input) }
                            }
                        }
                        Text(EngineeringModel.stateText(session.state))
                        if let status = session.view?.status { Text(status.detail).font(.footnote) }
                        ForEach(session.view?.actions ?? [], id: \.kind) { action in
                            Button(action.label.en) { model.owner.perform(action.kind) }
                                .disabled(action.availability != .enabled)
                        }
                        if case .chooseServer? = model.hostRequest {
                            Button("Keep the current server") {
                                model.hostRequest = nil
                                model.owner.cancelServerChoice()
                            }
                        }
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
                        Button("Remember this device") {
                            let supplied = password
                            password = ""
                            model.run { try await model.owner.rememberDevice(password: supplied) }
                        }
                        .disabled(session.state.identity == nil)
                        Button("Sign out") { model.run { try await model.owner.logout() } }
                    }
                    Section("Session seams") {
                        Button("Probe account request") { model.probeAccount() }
                            .disabled(session.state.identity == nil)
                        Button("Probe remote socket") { model.probeRemoteSocket() }
                            .disabled(session.state.identity == nil)
                        TextField("TV setup invite", text: $invite)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                        Button("Send this server to the TV") { model.sendToTV(invite) }
                            .disabled(invite.isEmpty)
                        if let probe = model.probe { Text(probe).font(.footnote) }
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
                        if let value = model.owner.playback.observation {
                            Text("Observed: \(Double(value.positionUS) / 1_000_000, specifier: "%.2f") s · \(value.playing ? "playing" : "paused")")
                        }
                        if let stop = model.owner.playbackStop { Text("Stopped: \(String(describing: stop))").font(.footnote) }
                        if let note = model.owner.engineeringNote { Text(note).font(.footnote) }
                        Text("Playback continues in the background and on the lock screen; a paused item is released after ten minutes there. Resume checkpoints use observed player time and are isolated by account and server.")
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
