import SwiftUI
import UIKit
import FerrexFoundation
import FerrexPresentationCore

/// Checking a remembered or new server (Android's `PhoneLoadingScreen`).
struct SessionLoadingView: View {
    let server: ServerKey?

    var body: some View {
        VStack(spacing: SessionPalette.gap) {
            ProgressView()
                .controlSize(.large)
                .tint(SessionPalette.accent)
            Text("Checking your Ferrex connection…")
                .font(.headline)
                .multilineTextAlignment(.center)
            if let server {
                Text(SessionServerLabel.text(for: server))
                    .font(.subheadline)
                    .foregroundStyle(SessionPalette.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
        .padding(SessionPalette.screenHorizontal)
        .accessibilityElement(children: .combine)
    }
}

/// Server address or connection-link entry (Android's
/// `PhoneServerConnectScreen`): validated offline before anything is sent, a
/// code link looked up first, typed problems inline. Over a session it is the
/// Change server picker, and its close button returns to the session.
struct SessionConnectView: View {
    @Bindable var model: SessionModel
    let cancellable: Bool
    @FocusState private var focused: Bool
    @Environment(\.openURL) private var openURL

    var body: some View {
        SessionPage {
            if cancellable {
                HStack {
                    Button {
                        model.cancelServerChoice()
                    } label: {
                        Image(systemName: "xmark")
                            .font(.title3.weight(.medium))
                            .foregroundStyle(SessionPalette.muted)
                            .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(model.isConnecting && !model.lookingUp)
                    .accessibilityLabel("Cancel")
                    .accessibilityHint("Keeps the current server.")
                    Spacer()
                }
                .padding(.bottom, SessionPalette.gapSmall)
            }
            SessionHeader(symbol: "server.rack", title: "Connect to Ferrex", detail: model.serverPickerCopy)
            if let server = model.currentServer {
                SessionServerLine(server: server)
                    .padding(.top, SessionPalette.gap)
            }
            SessionField(symbol: "link", focused: focused, invalid: model.connectionProblem != nil) {
                TextField("Server address or connection link", text: $model.serverDraft)
                    .privacySensitive()
                    .textContentType(.URL)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.go)
                    .focused($focused)
                    .onSubmit { connect() }
                    .disabled(model.isConnecting)
            }
            .padding(.top, SessionPalette.gapXLarge)
            .onChange(of: model.serverDraft) { model.serverDraftEdited() }
            if let problem = model.connectionProblem {
                SessionProblemLine(message: problem.message)
                    .padding(.top, SessionPalette.gapSmall)
                if let suggestion = model.suggestedAddress {
                    SessionRow(symbol: "lock", title: "Use \(suggestion)", detail: nil, tint: SessionPalette.accent,
                               enabled: !model.isBusy) { model.acceptSuggestion() }
                }
            }
            if let back = model.returnAction {
                SessionActionList(actions: [back], enabled: !model.isBusy) { action in
                    SessionActionRunner.run(action, model: model, openURL: openURL)
                }
                .padding(.top, SessionPalette.gap)
            }
            HStack {
                Spacer()
                SessionPrimaryAction(title: model.lookingUp ? "Looking up…" : "Connect", symbol: "arrow.right",
                                     busy: model.isConnecting, enabled: !model.serverDraft.isEmpty) { connect() }
            }
            .padding(.top, SessionPalette.gapLarge)
            if !model.connectActions.isEmpty {
                SessionActionList(actions: model.connectActions, enabled: !model.isBusy) { action in
                    SessionActionRunner.run(action, model: model, openURL: openURL)
                }
                .padding(.top, SessionPalette.gapXLarge)
            }
        }
        .onAppear { if model.serverDraft.isEmpty { focused = true } }
    }

    private func connect() {
        focused = false
        Task {
            await model.connect()
            // Announced after every attempt, also when the same problem comes back.
            if let problem = model.connectionProblem {
                UIAccessibility.post(notification: .announcement, argument: problem.message)
            }
        }
    }
}

/// Password and PIN use the same session route. Credentials live only in
/// the fields until submission. The sign-in choice comes from the Keychain.
struct SessionSignInView: View {
    @Bindable var model: SessionModel
    let server: ServerKey
    @State private var password = ""
    @State private var code = ""
    @State private var provider = false
    @State private var challenged = false
    @State private var pin = ""
    @State private var usePIN = false
    @State private var attempt: Task<Void, Never>?
    @Environment(\.scenePhase) private var scenePhase
    @FocusState private var field: Field?
    @Environment(\.openURL) private var openURL

    enum Field: Hashable { case deviceName, username, password, pin, code }

    var body: some View {
        SessionPage {
            SessionHeader(symbol: "person.crop.circle", title: "Sign in",
                          detail: pinSelected ? "Use your PIN on this phone." : provider ? "Use your provider in a browser." : "Use your Ferrex username and password.")
            SessionServerLine(server: server)
                .padding(.top, SessionPalette.gap)
            if let notice = model.signInNotice {
                SessionNoticeLine(message: notice)
                    .padding(.top, SessionPalette.gap)
            }
            if let profile = model.pinProfile {
                Picker("Sign in with", selection: $usePIN) {
                    Text("Password").tag(false)
                    Text("PIN").tag(true)
                }
                .pickerStyle(.segmented)
                .disabled(model.isBusy)
                .padding(.top, SessionPalette.gap)
                .onChange(of: usePIN) { _, selected in
                    clearFields()
                    provider = false
                    challenged = false
                    model.chooseSignInMethod()
                    field = selected ? .pin : .username
                }
                if usePIN {
                    SessionNoticeLine(message: "Sign in as \(profile.username) for viewing only.")
                        .privacySensitive()
                    Button("Forget PIN sign-in on this phone") { model.forgetPIN(profile) }
                        .disabled(model.isBusy)
                }
            }
            Group {
                if pinSelected {
                    SessionField(symbol: "lock", focused: field == .pin, invalid: model.signInProblem != nil) {
                        SecureField("PIN", text: $pin)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .submitLabel(.go)
                            .focused($field, equals: .pin)
                            .onSubmit { signIn() }
                    }
                } else {
                    passwordFields
                }
            }
            .disabled(model.isSigningIn || model.isSigningOut)
            .padding(.top, SessionPalette.gapLarge)
            if let problem = model.signInProblem {
                SessionProblemLine(message: problem == .refused(status: 401) && (provider || challenged)
                    ? "Sign-in failed. Try a new code." : problem.message)
                    .padding(.top, SessionPalette.gapSmall)
            }
            if !pinSelected, model.playerSignInURL != nil {
                Button(provider ? "Use password" : "Use provider") {
                    clearFields()
                    provider.toggle()
                    challenged = false
                    model.chooseSignInMethod()
                    field = provider ? .code : .username
                }
                .disabled(model.isBusy)
                .padding(.top, SessionPalette.gap)
            }
            HStack {
                Spacer()
                if model.isSigningIn {
                    Button("Cancel") { attempt?.cancel() }
                }
                SessionPrimaryAction(title: "Sign in", symbol: "arrow.right", busy: model.isSigningIn,
                                     enabled: canSubmit && !model.isSigningOut) { signIn() }
            }
            .padding(.top, SessionPalette.gapLarge)
            VStack(spacing: 0) {
                if !model.signInActions.isEmpty {
                    SessionActionList(actions: model.signInActions, enabled: !model.isBusy) { action in
                        SessionActionRunner.run(action, model: model, openURL: openURL)
                    }
                }
                if model.offersLocalChangeServer {
                    SessionActionList(actions: model.localSignInActions, enabled: !model.isBusy) { action in
                        SessionActionRunner.run(action, model: model, openURL: openURL)
                    }
                }
            }
            .padding(.top, SessionPalette.gapXLarge)
        }
        .onChange(of: model.signInProblem) { _, problem in
            if problem == .refused(status: 428), !provider {
                challenged = true
                field = password.isEmpty ? .password : .code
            }
            if let problem { UIAccessibility.post(notification: .announcement, argument: problem.message) }
        }
        .onAppear { if field == nil { field = model.usernameDraft.isEmpty ? .username : .password } }
        .onChange(of: model.usernameDraft) { _, _ in
            // A challenge applies only to the password just verified.
            if challenged && !model.isBusy {
                clearFields()
                challenged = false
                model.chooseSignInMethod()
            }
        }
        .onChange(of: server) { _, _ in
            attempt?.cancel()
            clearFields()
            usePIN = false
            provider = false
            challenged = false
        }
        .onChange(of: model.pinProfile) { _, _ in
            clearFields()
            usePIN = false
        }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active { clearFields() }
            if phase == .background { attempt?.cancel() }
        }
        .onDisappear { clearFields(); attempt?.cancel() }
    }

    private var passwordFields: some View {
        VStack(spacing: 0) {
            if model.offersDeviceName {
                SessionField(symbol: "iphone", focused: field == .deviceName, invalid: model.signInProblem == .invalidDeviceName) {
                    TextField("Name this device", text: $model.deviceNameDraft)
                        .privacySensitive()
                        .accessibilityHint("Used when this device first registers on the server.")
                        .textInputAutocapitalization(.words)
                        .submitLabel(.next)
                        .focused($field, equals: .deviceName)
                        .onSubmit { field = .username }
                }
                Text("A new device uses this name. If already registered, it keeps its name on the server.")
                    .font(.footnote)
                    .foregroundStyle(SessionPalette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.vertical, SessionPalette.gapSmall)
            }
            if provider, let url = model.playerSignInURL {
                Link("Open \(url.host ?? "server") in browser", destination: url)
                    .padding(.vertical, SessionPalette.gap)
                Text("Enter the player code here within two minutes.").font(.callout)
            } else {
                localFields
            }
            if provider || challenged {
                SessionField(symbol: "number", focused: field == .code, invalid: model.signInProblem == .refused(status: 401)) {
                    SecureField(provider ? "Player code" : "Authenticator or recovery code", text: $code)
                        .textContentType(.oneTimeCode)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.go)
                        .focused($field, equals: .code)
                        .onSubmit { signIn() }
                }
            }
        }
    }

    private var localFields: some View {
        VStack(spacing: 0) {
            SessionField(symbol: "person", focused: field == .username, invalid: false) {
                TextField("Username", text: $model.usernameDraft)
                    .privacySensitive()
                    .textContentType(.username)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.next)
                    .focused($field, equals: .username)
                    .onSubmit { field = .password }
            }
            SessionField(symbol: "key", focused: field == .password, invalid: model.signInProblem != nil) {
                SecureField("Password", text: $password)
                    .textContentType(.password)
                    .submitLabel(challenged ? .next : .go)
                    .focused($field, equals: .password)
                    .onSubmit { if challenged { field = .code } else { signIn() } }
            }
        }
    }

    private var pinSelected: Bool { usePIN && model.pinProfile != nil }
    private var canSubmit: Bool {
        if pinSelected { return !pin.isEmpty }
        if provider { return model.playerSignInURL != nil && !code.isEmpty }
        if challenged && code.isEmpty { return false }
        return !model.usernameDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !password.isEmpty
    }

    private func clearFields() {
        password = ""
        code = ""
        pin = ""
    }

    private func signIn() {
        guard canSubmit, !model.isBusy else { return }
        field = nil
        if pinSelected, let profile = model.pinProfile {
            let supplied = pin
            clearFields()
            attempt = model.submitSignIn(on: server) { await $0.signIn(pin: supplied, profile: profile) }
        } else {
            let supplied = provider ? "" : password
            let value = code.trimmingCharacters(in: .whitespacesAndNewlines)
            let proof: NativeSignInCode? = provider ? .provider(value) : challenged ? .authenticator(value) : nil
            clearFields()
            attempt = model.submitSignIn(on: server) { session in
                await session.signIn(password: supplied, code: proof)
                guard !Task.isCancelled, scenePhase == .active, !provider else { return }
                if session.signInProblem == .refused(status: 428) ||
                    (challenged && session.signInProblem == .refused(status: 401)) {
                    password = supplied
                    field = .code
                }
            }
        }
    }
}

/// The session cannot be used now (Android's `PhoneRecoverableScreen`): the
/// lifecycle's status and actions, or local copy for a native failure.
struct SessionRecoveryView: View {
    let model: SessionModel
    let failure: NativeSessionFailure
    @Environment(\.openURL) private var openURL

    var body: some View {
        let recovery = model.recovery(for: failure)
        SessionPage {
            SessionHeader(symbol: SessionActionRunner.symbol(for: failure), title: recovery.title,
                          detail: recovery.detail)
            if let server = model.currentServer {
                SessionServerLine(server: server)
                    .padding(.top, SessionPalette.gap)
            }
            if failure.recoversAutomatically {
                Label("Ferrex tries again by itself.", systemImage: "arrow.triangle.2.circlepath")
                    .font(.subheadline)
                    .foregroundStyle(SessionPalette.muted)
                    .padding(.top, SessionPalette.gap)
            }
            if !recovery.actions.isEmpty {
                SessionActionList(actions: recovery.actions, enabled: !model.isBusy) { action in
                    SessionActionRunner.run(action, model: model, openURL: openURL)
                }
                .padding(.top, SessionPalette.gapXLarge)
            }
        }
    }
}

/// Runs an action from any session screen.
@MainActor
enum SessionActionRunner {
    static func run(_ action: SessionRecoveryAction, model: SessionModel, openURL: OpenURLAction) {
        switch action {
        case .openSettings:
            if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
        default:
            Task { await model.run(action) }
        }
    }

    static func symbol(for failure: NativeSessionFailure) -> String {
        switch failure {
        case .connection: return "link"
        case .networkUnavailable: return "wifi.slash"
        case .localNetworkDenied: return "wifi.exclamationmark"
        case .proxyChanged: return "arrow.triangle.branch"
        case .backgrounded: return "pause.circle"
        case .secureStorageUnavailable: return "lock"
        case .unavailable: return "icloud.slash"
        case .accessRejected: return "hand.raised"
        case .clockMismatch: return "clock"
        }
    }
}
