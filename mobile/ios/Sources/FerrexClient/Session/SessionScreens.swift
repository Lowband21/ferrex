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

/// Device-bound password sign-in (Android's `PhoneLoginScreen`): why it shows
/// again, username and password, typed refusals, then the lifecycle's actions.
/// The password lives only in this view and is cleared before it is sent.
struct SessionSignInView: View {
    @Bindable var model: SessionModel
    let server: ServerKey
    @State private var password = ""
    @FocusState private var field: Field?
    @Environment(\.openURL) private var openURL

    enum Field: Hashable { case deviceName, username, password }

    var body: some View {
        SessionPage {
            SessionHeader(symbol: "person.crop.circle", title: "Sign in",
                          detail: "Use your Ferrex username and password.")
            SessionServerLine(server: server)
                .padding(.top, SessionPalette.gap)
            if let notice = model.signInNotice {
                SessionNoticeLine(message: notice)
                    .padding(.top, SessionPalette.gap)
            }
            VStack(spacing: 0) {
                if model.offersDeviceName {
                    SessionField(symbol: "iphone", focused: field == .deviceName, invalid: model.signInProblem == .invalidDeviceName) {
                        TextField("Name this device", text: $model.deviceNameDraft)
                            .accessibilityHint("This name is visible on your server.")
                            .textInputAutocapitalization(.words)
                            .submitLabel(.next)
                            .focused($field, equals: .deviceName)
                            .onSubmit { field = .username }
                    }
                }
                SessionField(symbol: "person", focused: field == .username, invalid: false) {
                    TextField("Username", text: $model.usernameDraft)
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
                        .submitLabel(.go)
                        .focused($field, equals: .password)
                        .onSubmit { signIn() }
                }
            }
            .disabled(model.isSigningIn || model.isSigningOut)
            .padding(.top, SessionPalette.gapLarge)
            if let problem = model.signInProblem {
                SessionProblemLine(message: problem.message)
                    .padding(.top, SessionPalette.gapSmall)
            }
            HStack {
                Spacer()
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
            if let problem { UIAccessibility.post(notification: .announcement, argument: problem.message) }
        }
        .onAppear { if field == nil { field = model.usernameDraft.isEmpty ? .username : .password } }
    }

    private var canSubmit: Bool {
        !model.usernameDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !password.isEmpty
    }

    private func signIn() {
        guard canSubmit else { return }
        let supplied = password
        password = ""
        Task { await model.signIn(password: supplied) }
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
