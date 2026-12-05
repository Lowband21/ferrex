import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore

/// The session slice's UI state: one per app, owned by `SessionGate` and put
/// into its content's environment.
///
/// Other slices read it with `@Environment(SessionModel.self)`:
/// - `contentAuthority`: the verified session's `Authority` while signed-in
///   content is shown. The shell binds navigation to it (`Bind`), and data
///   slices key reloads on it rather than on `state`, which changes with every
///   access renewal.
/// - `send(_:)` and `openWebSocket(_:)`: U2's authorized request seam.
/// - `signOut()`, `changeServer()`, `perform(_:)`: account and recovery actions.
/// - `onStateChange` and `onClearCaches`: wired from above the gate through
///   `SessionGateHooks`, so the shell sees every state, sign-out included.
///
/// It routes on FerrexFoundation's typed state and never decides authority.
@MainActor
@Observable
public final class SessionModel {
    /// The owner's typed state, as last published.
    public private(set) var state: NativeSessionState
    /// The shared lifecycle's view, as last published.
    public private(set) var view: ConnectionView?
    /// The verified session whose content stays mounted (see
    /// `SessionRouting.carriedContent`); nil when no content may show.
    public private(set) var content: NativeSessionIdentity?
    /// A Change server choice in progress.
    public private(set) var serverChoice: SessionServerChoice?
    /// Why the last address or connect failed, for the connection screen.
    public private(set) var connectionProblem: SessionConnectionProblem?
    /// Why the last sign-in failed, for the sign-in screen.
    public private(set) var signInProblem: SessionSignInProblem?
    /// A connection-code link is being looked up.
    public private(set) var lookingUp = false
    /// The connection field's text; it survives the screen being replaced.
    public var serverDraft = ""
    /// The sign-in username; the password is never kept here.
    public var usernameDraft = ""
    /// The device name for a chosen-name sign-in (`SessionDeviceSignIn`);
    /// unused while the runtime offers none.
    public var deviceNameDraft = ""
    private(set) var activity: SessionActivity = .idle

    /// The owner purged its resume cache for this scope (`account` nil for the
    /// whole server); the app's own image and media caches clear theirs.
    @ObservationIgnored public var onClearCaches: (@MainActor (ServerKey, AccountKey?) -> Void)?

    /// Called with the state when set, then after every change (the shell
    /// follows it; see `SessionGateHooks`).
    @ObservationIgnored public var onStateChange: (@MainActor (NativeSessionState) -> Void)? {
        didSet { onStateChange?(state) }
    }

    private let runtime: any SessionRuntime
    private let resolveLink: @MainActor (String) async throws -> ConnectionProfile
    @ObservationIgnored private var started = false
    /// Bumped by each connect and by a cancel that abandons a lookup.
    @ObservationIgnored private var attempt = 0
    /// False after the user ended the session, until the next verified one.
    @ObservationIgnored private var carriesContent = true

    public convenience init(runtime: any SessionRuntime) {
        self.init(runtime: runtime, resolveLink: SessionModel.resolveDirectoryLink)
    }

    init(runtime: any SessionRuntime, resolveLink: @escaping @MainActor (String) async throws -> ConnectionProfile) {
        self.runtime = runtime
        self.resolveLink = resolveLink
        state = runtime.state
        view = runtime.view
        content = SessionRouting.carriedContent(nil, into: runtime.state)
        deviceNameDraft = runtime.deviceSignIn?.proposedDeviceName ?? ""
        runtime.onChange = { [weak self] in self?.runtimeChanged() }
        runtime.onHostRequest = { [weak self] request in self?.hostRequested(request) }
    }

    private static func resolveDirectoryLink(_ link: String) async throws -> ConnectionProfile {
        try await resolveConnectionLink(input: link)
    }

    // MARK: - What the gate shows

    public var route: SessionRoute {
        SessionRouting.route(state: state, content: content, choosingServer: serverChoice != nil, activity: activity)
    }

    /// The verified session's authority while its content is shown.
    public var contentAuthority: Authority? { content?.authority }

    /// Identity of the mounted content; changes with the server or account only.
    public var contentKey: SessionContentKey? { content.map(SessionContentKey.init) }

    /// A short line over the content while its session reconnects, or nil.
    public var contentStatus: String? {
        content == nil ? nil : SessionRouting.contentStatus(state: state, view: view)
    }

    /// The server the screens name as current.
    public var currentServer: ServerKey? { state.server ?? content?.server ?? serverChoice?.current }

    /// What the recovery screen shows for `failure`.
    public func recovery(for failure: NativeSessionFailure) -> SessionRecovery {
        SessionRecovery(failure: failure, view: view)
    }

    /// Why sign-in is shown again, in the lifecycle's copy when it has some;
    /// nothing for a first sign-in.
    public var signInNotice: String? {
        switch state {
        case .signedOut(_, .noSession), .authenticating: return nil
        case .signedOut(_, .signedOut): return lifecycleDetail ?? "You signed out of this server."
        case .signedOut(_, .changedServer): return lifecycleDetail ?? "Sign in to continue on this server."
        case .expired: return lifecycleDetail ?? "Your sign-in expired. Sign in again to continue."
        default: return nil
        }
    }

    private var lifecycleDetail: String? {
        guard let view else { return nil }
        switch view.state {
        case .signedOut, .loginExpired: return view.status.detail
        default: return nil
        }
    }

    /// The actions a sign-in screen offers: the lifecycle's, or Change server
    /// when its lifecycle has ended (after a sign-out).
    public var signInActions: [SessionRecoveryAction] {
        if let view { return view.actions.map { SessionRecoveryAction.lifecycle($0) } }
        return []
    }

    /// Change server is available without a lifecycle action to take it.
    public var offersLocalChangeServer: Bool { view == nil }

    /// A user command is in flight; screens disable their other actions.
    public var isBusy: Bool { activity != .idle }

    /// A connect, or its code lookup, is in flight.
    public var isConnecting: Bool { activity == .connecting }

    /// A sign-in is in flight.
    public var isSigningIn: Bool {
        if case .signingIn = activity { return true }
        return false
    }

    /// Sign-in asks for a device name (only when the runtime offers the seam).
    public var offersDeviceName: Bool { runtime.deviceSignIn != nil }

    /// The connection screen's line, as Android's `serverPickerCopy`: why no
    /// server is chosen, or what Change server does, in the lifecycle's copy.
    public var serverPickerCopy: String {
        if let view {
            if case .noServer = view.state { return view.status.detail }
            if let change = view.actions.first(where: { $0.kind == .changeServer }) { return change.detail.en }
        }
        return "Enter a server address or Ferrex connection link to start."
    }

    /// The HTTPS form an insecure-address problem suggests.
    public var suggestedAddress: String? {
        guard case .insecureAddress(let suggestion?)? = connectionProblem else { return nil }
        return suggestion
    }

    /// The lifecycle's actions the connection screen offers: all but Change
    /// server, which that screen is.
    public var connectActions: [SessionRecoveryAction] {
        (view?.actions ?? []).filter { $0.kind != .changeServer }.map { SessionRecoveryAction.lifecycle($0) }
    }

    // MARK: - Commands

    /// Starts the runtime once. The inert test-host runtime starts nothing.
    public func start() {
        guard !started else { return }
        started = true
        do {
            try runtime.start()
        } catch {
            // The owner published the failure (`.failed(.secureStorageUnavailable)`).
        }
        runtimeChanged()
    }

    public func stop() {
        guard started else { return }
        started = false
        runtime.stop()
    }

    /// Validates `serverDraft` offline, looks up a code link, then connects.
    /// Nothing reaches the owner until the input is valid.
    public func connect() async {
        guard activity == .idle else { return }
        connectionProblem = nil
        let input: SessionConnectionInput
        switch SessionConnectionInput.validate(serverDraft) {
        case .success(let value): input = value
        case .failure(let problem):
            connectionProblem = problem
            return
        }
        attempt += 1
        let mine = attempt
        activity = .connecting
        defer {
            if attempt == mine {
                activity = .idle
                lookingUp = false
            }
        }
        let endpoint: String
        switch input {
        case .address(let value, let identity), .direct(let value, let identity):
            guard !choosesCurrentServer(identity) else {
                connectionProblem = .alreadyCurrent
                return
            }
            endpoint = value
        case .connectionCode(let link):
            lookingUp = true
            let profile: ConnectionProfile
            do {
                profile = try await resolveLink(link)
            } catch {
                if attempt == mine, !(error is CancellationError) { connectionProblem = .connection(.codeUnavailable) }
                return
            }
            // Cancelled while it was looking up: nothing is sent.
            guard attempt == mine else { return }
            lookingUp = false
            guard !choosesCurrentServer(profile.identity) else {
                connectionProblem = .alreadyCurrent
                return
            }
            endpoint = profile.savedEndpoint
        }
        do {
            try await runtime.connect(input: endpoint)
            serverChoice = nil
        } catch {
            connectionProblem = SessionConnectionProblem(connectError: error)
        }
    }

    /// Replaces `serverDraft` with the HTTPS form an insecure-address problem suggested.
    public func acceptSuggestion() {
        guard let suggestion = suggestedAddress else { return }
        serverDraft = suggestion
        connectionProblem = nil
    }

    /// Clears the connection screen's problem once its text changes.
    public func serverDraftEdited() {
        if connectionProblem != nil { connectionProblem = nil }
    }

    /// Device-bound password sign-in as `usernameDraft`. The caller clears its
    /// password field before awaiting this; the model never stores it.
    public func signIn(password: String) async {
        guard activity == .idle, let server = state.server else { return }
        let username = usernameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !username.isEmpty, !password.isEmpty else {
            signInProblem = .missingCredentials
            return
        }
        signInProblem = nil
        activity = .signingIn(server: server)
        defer { activity = .idle }
        do {
            if let device = runtime.deviceSignIn {
                let name = deviceNameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                try await device.login(username: username, password: password,
                                       deviceName: name.isEmpty ? device.proposedDeviceName : name)
            } else {
                try await runtime.login(username: username, password: password)
            }
        } catch {
            signInProblem = SessionSignInProblem(signInError: error)
        }
    }

    /// Signs this device out. Content goes at once; the screens follow the
    /// owner to sign-in. When the server could not confirm the revocation the
    /// local session is already gone, so reconnecting shows sign-in again.
    public func signOut() async {
        endContent()
        signInProblem = nil
        do {
            try await runtime.logout()
        } catch {
            guard SessionSignOutProblem(signOutError: error) == .serverUnconfirmed else { return }
            try? await runtime.reconnect()
        }
    }

    /// Opens the server picker: the lifecycle's own when it offers Change
    /// server (answered through `NativeHostRequest.chooseServer`), otherwise a
    /// local one (a sign-in screen after sign-out has no lifecycle).
    public func changeServer() {
        let offered = view?.actions.contains(where: { $0.kind == .changeServer && $0.availability == .enabled }) ?? false
        if offered {
            runtime.perform(.changeServer)
        } else {
            openServerChoice(current: state.server ?? content?.server)
        }
    }

    /// Closes the server picker; the current session stays as it was. A code
    /// lookup in flight is abandoned; a connect already sent is not.
    public func cancelServerChoice() {
        guard serverChoice != nil else { return }
        if lookingUp {
            attempt += 1
            activity = .idle
            lookingUp = false
        }
        serverChoice = nil
        connectionProblem = nil
        runtime.cancelServerChoice()
    }

    /// Takes a recovery action. Sign out keeps its failure visible; Reset
    /// connection ends the content at once.
    public func perform(_ kind: ConnectionActionKind) async {
        switch kind {
        case .signOut:
            await signOut()
        case .changeServer:
            changeServer()
        case .resetConnection:
            endContent()
            runtime.perform(.resetConnection)
        default:
            runtime.perform(kind)
        }
    }

    /// Connects to the remembered server again; failures are published.
    public func reconnect() async {
        do { try await runtime.reconnect() } catch {}
    }

    // MARK: - Authorized request seam (U2)

    /// One request through the verified session's route. Throws
    /// `NativeRequestError.notReady` while no session is verified.
    public func send(_ request: NativeRequest) async throws -> NativeResponse {
        try await runtime.send(request)
    }

    /// A WebSocket on the verified session's route, retired with the session.
    public func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket {
        try runtime.openWebSocket(request)
    }

    // MARK: - Runtime events

    private func runtimeChanged() {
        let next = runtime.state
        if state != next {
            state = next
            onStateChange?(next)
        }
        let nextView = runtime.view
        if view != nextView { view = nextView }
        let carried: NativeSessionIdentity?
        if case .ready(let identity) = next {
            carriesContent = true
            carried = identity
        } else {
            carried = carriesContent ? SessionRouting.carriedContent(content, into: next) : nil
        }
        if content != carried { content = carried }
        if case .noServer = next, serverChoice != nil { serverChoice = nil }
    }

    private func hostRequested(_ request: NativeHostRequest) {
        switch request {
        case .chooseServer(let current):
            openServerChoice(current: current)
        case .clearCaches(let server, let account):
            onClearCaches?(server, account)
        case .exportDiagnostics:
            break // U23: the phone does not advertise diagnostics export yet.
        }
    }

    private func openServerChoice(current: ServerKey?) {
        connectionProblem = nil
        if let enterable = SessionServerLabel.enterable(current) { serverDraft = enterable }
        serverChoice = SessionServerChoice(current: current)
    }

    /// Change server named the server it would replace (Android refuses this too).
    private func choosesCurrentServer(_ identity: String) -> Bool {
        guard let choice = serverChoice, let current = choice.current else { return false }
        return identity == current
    }

    private func endContent() {
        carriesContent = false
        if content != nil { content = nil }
    }
}
