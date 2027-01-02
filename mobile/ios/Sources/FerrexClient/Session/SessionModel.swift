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
    let downloads = DeviceDownloads()
    /// The owner's typed state, as last published.
    public private(set) var state: NativeSessionState
    /// The shared lifecycle's view, as last published.
    public private(set) var view: ConnectionView?
    /// Rises each time the server is back in this session; a page reads again
    /// then what an outage left unread (`onServerReturn`).
    public private(set) var restorations: UInt64
    /// The verified session whose content stays mounted (see
    /// `SessionRouting.carriedContent`); nil when no content may show.
    public private(set) var content: NativeSessionIdentity?
    /// A Change server choice in progress.
    public private(set) var serverChoice: SessionServerChoice?
    /// Why the last address or connect failed, for the connection screen.
    public private(set) var connectionProblem: SessionConnectionProblem?
    /// Why the last sign-in failed, for the sign-in screen.
    public private(set) var signInProblem: SessionSignInProblem?
    public private(set) var pinProfile: NativePINProfile?
    /// A connection-code link is being looked up.
    public private(set) var lookingUp = false
    /// The last server the session named (kept through connection failures,
    /// which name none); nil once no server is chosen.
    public private(set) var rememberedServer: ServerKey?
    /// After a Change server whose connect failed (the owner already left the
    /// previous session): the previous server's address, to connect back to it.
    public private(set) var returnServer: String?
    /// The last connect failure was for an address the user entered.
    private(set) var typedFailure = false
    /// The user signed out of this server; sign-in keeps saying so through the
    /// reconnect that follows, until a session is verified or the server changes.
    private(set) var endedBySignOut = false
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

    /// Called each time the server is back in this session, after the state.
    @ObservationIgnored var onRestored: (@MainActor () -> Void)?

    /// Durable mutations must pass through the owner of this session.
    /// An inert or development runtime never gains a live writer.
    var writeOwner: NativeAuthorityOwner? { (runtime as? LiveSessionRuntime)?.owner }

    @ObservationIgnored var diagnostics: NativeDiagnostics?
    @ObservationIgnored var onExportDiagnostics: (@MainActor () -> Void)?
    @ObservationIgnored var onEndContent: (@MainActor () -> Void)?
    private let runtime: any SessionRuntime
    private let resolveLink: @MainActor (String) async throws -> ConnectionProfile
    @ObservationIgnored private var started = false
    /// Bumped by each connect and by a cancel that abandons a lookup.
    @ObservationIgnored private var attempt = 0
    @ObservationIgnored private var queuedSignIn: UUID?
    /// False after the user ended the session, until the next verified one.
    @ObservationIgnored private var carriesContent = true

    public convenience init(runtime: any SessionRuntime) {
        self.init(runtime: runtime, resolveLink: SessionModel.resolveDirectoryLink)
    }

    init(runtime: any SessionRuntime, resolveLink: @escaping @MainActor (String) async throws -> ConnectionProfile) {
        self.runtime = runtime
        self.resolveLink = resolveLink
        state = runtime.state
        pinProfile = runtime.phone?.pinProfile
        view = runtime.view
        restorations = runtime.restorations
        content = SessionRouting.carriedContent(nil, into: runtime.state)
        rememberedServer = runtime.state.server
        deviceNameDraft = runtime.deviceSignIn?.proposedDeviceName ?? ""
        runtime.onChange = { [weak self] in self?.runtimeChanged() }
        runtime.onHostRequest = { [weak self] request in self?.hostRequested(request) }
    }

    private static func resolveDirectoryLink(_ link: String) async throws -> ConnectionProfile {
        try await resolveConnectionLink(input: link)
    }

    // MARK: - What the gate shows

    public var route: SessionRoute {
        SessionRouting.route(state: state, content: content, choosingServer: serverChoice != nil, activity: activity,
                             remembered: rememberedServer, typedFailure: typedFailure)
    }

    /// The verified session's authority while its content is shown.
    public var contentAuthority: Authority? { content?.authority }

    /// Identity of the mounted content, including the login scope.
    public var contentKey: SessionContentKey? { content.map(SessionContentKey.init) }

    /// A short line over the content while its session reconnects, or nil.
    public var contentStatus: String? {
        content == nil ? nil : SessionRouting.contentStatus(state: state, view: view)
    }

    /// The server the screens name as current.
    public var currentServer: ServerKey? {
        state.server ?? content?.server ?? serverChoice?.current ?? rememberedServer
    }

    /// What the recovery screen shows for `failure`.
    public func recovery(for failure: NativeSessionFailure) -> SessionRecovery {
        if endedBySignOut, failure == .secureStorageUnavailable { return .unfinishedSignOut }
        return SessionRecovery(failure: failure, view: view)
    }

    /// Why sign-in is shown again, in the lifecycle's copy when it has some;
    /// nothing for a first sign-in.
    public var signInNotice: String? {
        if isSigningOut { return "Signing out…" }
        switch state {
        case .signedOut(_, .noSession): return endedBySignOut ? "You signed out of this server." : nil
        case .authenticating: return nil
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

    /// Reset connection is available without a lifecycle action to take it
    /// (after a sign-out ended the lifecycle; Android keeps offering it there).
    public var offersLocalReset: Bool { view == nil && state.server != nil && !isSigningOut }

    /// What sign-in offers when no lifecycle lists actions: Change server, and
    /// Reset connection while a server is known.
    public var localSignInActions: [SessionRecoveryAction] {
        guard offersLocalChangeServer else { return [] }
        return offersLocalReset ? [.changeServer, .resetConnection] : [.changeServer]
    }

    /// The connection screen's way back after a failed Change server.
    public var returnAction: SessionRecoveryAction? { returnServer.map { SessionRecoveryAction.returnToServer($0) } }

    /// A user command is in flight; screens disable their other actions.
    public var isBusy: Bool { activity != .idle }

    /// A connect, or its code lookup, is in flight.
    public var isConnecting: Bool { activity == .connecting }

    /// A sign-in is in flight.
    public var isSigningIn: Bool {
        if case .signingIn = activity { return true }
        return false
    }

    /// A sign-out is waiting for the server.
    public var isSigningOut: Bool {
        if case .signingOut = activity { return true }
        return false
    }

    /// Sign-in asks for a device name (only when the runtime offers the seam).
    public var offersDeviceName: Bool { runtime.deviceSignIn != nil }
    public var playerSignInURL: URL? { runtime.deviceSignIn?.playerSignInURL }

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
        queuedSignIn = nil
        guard started else { return }
        started = false
        runtime.stop()
    }

    /// Validates `serverDraft` offline, looks up a code link, then connects.
    /// Nothing reaches the owner until the input is valid.
    public func connect() async {
        guard activity == .idle else { return }
        connectionProblem = nil
        typedFailure = false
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
        let leaving = serverChoice
        do {
            try await runtime.connect(input: endpoint)
            switch input {
            case .direct, .connectionCode: serverDraft = ""
            case .address: break
            }
            serverChoice = nil
            returnServer = nil
        } catch {
            connectionProblem = SessionConnectionProblem(connectError: error)
            typedFailure = true
            if let leaving {
                // The owner retired the previous session before it dialled, so
                // Cancel can no longer keep it: the choice is spent, and the
                // previous server is offered by its address when it has one.
                serverChoice = nil
                returnServer = SessionServerLabel.enterable(leaving.current) ?? returnServer
            }
        }
    }

    /// Connects back to the server a failed Change server left.
    public func returnToPreviousServer() async {
        guard let returnServer, activity == .idle else { return }
        serverDraft = returnServer
        await connect()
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
        typedFailure = false
    }

    /// A tap must still belong to the same sign-in screen when its task
    /// starts. Never pair a password or PIN with later form edits or a
    /// different server selection, even if the user has switched back.
    func submitSignIn(on server: ServerKey,
                      _ submit: @escaping @MainActor (SessionModel) async -> Void) -> Task<Void, Never>? {
        guard !isBusy, state.needsSignIn, route == .signIn(server: server) else { return nil }
        let pending = UUID()
        queuedSignIn = pending
        let username = usernameDraft
        let device = deviceNameDraft
        return Task { [weak self] in
            guard let self, self.queuedSignIn == pending else { return }
            self.queuedSignIn = nil
            guard !Task.isCancelled, !self.isBusy, self.route == .signIn(server: server),
                  self.usernameDraft.utf8.elementsEqual(username.utf8),
                  self.deviceNameDraft.utf8.elementsEqual(device.utf8) else { return }
            await submit(self)
        }
    }

    /// Device-bound password sign-in as `usernameDraft`. The caller clears its
    /// password field before awaiting this; the model never stores it.
    public func signIn(password: String, code: NativeSignInCode? = nil) async {
        guard !Task.isCancelled, activity == .idle, case .signIn(let server) = route else { return }
        let username = usernameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let playerCode = code?.playerCode
        guard playerCode.map({ !$0.isEmpty && playerSignInURL != nil }) ?? (!username.isEmpty && !password.isEmpty) else {
            signInProblem = .missingCredentials
            return
        }
        signInProblem = nil
        activity = .signingIn(server: server)
        defer { activity = .idle }
        do {
            if let device = runtime.deviceSignIn {
                let name = deviceNameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                guard let label = NativeClientIdentity.displayName(name.isEmpty ? device.proposedDeviceName : name) else {
                    signInProblem = .invalidDeviceName
                    return
                }
                deviceNameDraft = label
                try await device.login(username: username, password: password, deviceName: label, code: code)
            } else {
                guard code == nil else { throw SessionSignInProblem.notCurrent }
                try await runtime.login(username: username, password: password)
            }
        } catch {
            guard !Task.isCancelled, state.server == server, state.identity == nil else { return }
            diagnostics?.record(.signInRefused)
            signInProblem = SessionSignInProblem(signInError: error)
        }
    }

    func chooseSignInMethod() {
        queuedSignIn = nil
        signInProblem = nil
    }

    func forgetPIN(_ profile: NativePINProfile) {
        guard !isBusy, profile == pinProfile, let phone = runtime.phone else { return }
        do {
            try phone.forgetPIN(profile)
            signInProblem = nil
            pinProfile = phone.pinProfile
        } catch { signInProblem = SessionSignInProblem(signInError: error) }
    }

    func signIn(pin: String, profile: NativePINProfile) async {
        guard !Task.isCancelled, activity == .idle, case .signIn(let server) = route, state.needsSignIn,
              pinProfile == profile, let phone = runtime.phone, phone.pinProfile == profile else { return }
        signInProblem = nil
        activity = .signingIn(server: server)
        defer { activity = .idle }
        do {
            diagnostics?.record(.pinSignIn)
            try await phone.login(pin: pin, profile: profile)
        } catch {
            guard !Task.isCancelled, state.server == server, state.identity == nil, pinProfile == profile else { return }
            diagnostics?.record(.signInRefused)
            if let failure = error as? NativePINFailure { signInProblem = .pin(failure) }
            else { signInProblem = SessionSignInProblem(signInError: error) }
        }
    }

    /// Signs this device out. Content goes at once; the screens follow the
    /// owner to sign-in. When the server could not confirm the revocation the
    /// local session is already gone, so reconnecting shows sign-in again.
    public func signOut() async {
        let server = state.server ?? content?.server
        endContent()
        signInProblem = nil
        endedBySignOut = true
        // Sign-in shows at once while the server confirms the revocation, which
        // can take as long as the request timeout when offline.
        if let server, activity == .idle { activity = .signingOut(server: server) }
        defer { if isSigningOut { activity = .idle } }
        do {
            try await runtime.logout()
        } catch {
            guard SessionSignOutProblem(signOutError: error) == .serverUnconfirmed else { return }
            try? await runtime.reconnect()
        }
    }

    /// After confirmation, prefill the existing picker. No URL can initiate
    /// a dial, look up a directory code or commit a server choice itself.
    func offerConnection(_ link: String) {
        guard !isBusy else { return }
        switch SessionConnectionInput.validate(link) {
        case .success(.direct), .success(.connectionCode): break
        default: return
        }
        if serverChoice == nil, currentServer != nil { changeServer() }
        serverDraft = link
        serverDraftEdited()
    }

    /// Opens the server picker: the lifecycle's own when it offers Change
    /// server (answered through `NativeHostRequest.chooseServer`), otherwise a
    /// local one (a sign-in screen after sign-out has no lifecycle).
    public func changeServer() {
        let offered = view?.actions.contains(where: { $0.kind == .changeServer && $0.availability == .enabled }) ?? false
        if offered {
            runtime.perform(.changeServer)
        } else {
            openServerChoice(current: state.server ?? content?.server ?? rememberedServer)
        }
    }

    /// Reset connection: the lifecycle's own when it lists it; after a
    /// sign-out ended the lifecycle, reconnects first so Rust can take it.
    public func resetConnection() async {
        if enabled(.resetConnection) {
            endContent()
            runtime.perform(.resetConnection)
            return
        }
        guard view == nil, state.server != nil, activity == .idle else { return }
        try? await runtime.reconnect()
        if enabled(.resetConnection) {
            endContent()
            runtime.perform(.resetConnection)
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
        serverDraft = ""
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
            await resetConnection()
        default:
            runtime.perform(kind)
        }
    }

    /// Takes a local action from a session screen.
    public func run(_ action: SessionRecoveryAction) async {
        switch action {
        case .lifecycle(let lifecycle): await perform(lifecycle.kind)
        case .reconnect: await reconnect()
        case .changeServer: changeServer()
        case .resetConnection: await resetConnection()
        case .returnToServer: await returnToPreviousServer()
        case .openSettings: break
        }
    }

    private func enabled(_ kind: ConnectionActionKind) -> Bool {
        view?.actions.contains { $0.kind == kind && $0.availability == .enabled } ?? false
    }

    /// Connects to the remembered server again; failures are published.
    public func reconnect() async {
        do { try await runtime.reconnect() } catch {}
    }

    // MARK: - Authorized request seam (U2)

    /// One request through the verified session's route. Throws
    /// `NativeRequestError.notReady` while no session is verified.
    ///
    /// The diagnostics record a failure. Without `recorded` they do not, for what the app asks
    /// again and again and nobody misses.
    public func send(_ request: NativeRequest, recorded: Bool = true) async throws -> NativeResponse {
        let current = state.identity?.authority
        let record = recorded ? diagnostics?.eventReceiver() : nil
        do {
            let response = try await runtime.send(request)
            if current != nil, current == state.identity?.authority, !Task.isCancelled,
               let event = NativeDiagnosticEvent.response(status: response.status) {
                record?(event)
            }
            return response
        } catch {
            if current != nil, current == state.identity?.authority, !Task.isCancelled,
               (error as? NativeRequestError) == .unreachable {
                record?(.requestInterrupted)
            }
            throw error
        }
    }

    /// A WebSocket on the verified session's route, retired with the session.
    public func openWebSocket(_ request: NativeWebSocketRequest) throws -> NativeWebSocket {
        try runtime.openWebSocket(request)
    }

    // MARK: - Runtime events

    private func runtimeChanged() {
        let next = runtime.state
        let profile = runtime.phone?.pinProfile
        if next != state || pinProfile != profile { queuedSignIn = nil }
        if pinProfile != profile { pinProfile = profile }
        if let server = next.server, let previous = rememberedServer, server != previous {
            // Another server: nothing typed or refused on the previous one carries over.
            onEndContent?()
            signInProblem = nil
            usernameDraft = ""
            endedBySignOut = false
        }
        if let server = next.server {
            if rememberedServer != server {
                rememberedServer = server
                deviceNameDraft = runtime.deviceSignIn?.proposedDeviceName ?? ""
            }
        } else if case .noServer = next {
            if rememberedServer != nil { onEndContent?() }
            rememberedServer = nil
            deviceNameDraft = runtime.deviceSignIn?.proposedDeviceName ?? ""
            usernameDraft = ""
            returnServer = nil
        }
        if state != next {
            state = next
            onStateChange?(next)
        }
        let nextView = runtime.view
        if view != nextView { view = nextView }
        let carried: NativeSessionIdentity?
        if case .ready(let identity) = next {
            // Only the explicit local PIN choice may offer an account on
            // the next sign-in. A password form belongs to this login.
            if !usernameDraft.isEmpty { usernameDraft = "" }
            carriesContent = true
            endedBySignOut = false
            typedFailure = false
            returnServer = nil
            carried = identity
        } else {
            carried = carriesContent ? SessionRouting.carriedContent(content, into: next) : nil
        }
        if content != carried { content = carried }
        if case .noServer = next, serverChoice != nil { serverChoice = nil }
        if case .failed(.connection(let reason)) = next, activity == .idle, rememberedServer == nil,
           connectionProblem == nil {
            // A failure the owner published with no server to recover: the
            // connection screen says why.
            connectionProblem = .connection(reason)
        }
        if case .idle = next, content != nil { endContentIfIdleLasts() }
        let back = runtime.restorations
        if restorations != back {
            restorations = back
            onRestored?()
        }
    }

    /// The owner rests in `.idle` when its driver is gone (an authority loss,
    /// a stop, a sign-out made elsewhere); only the synchronous hop inside a
    /// redial passes through it on the way to `.connecting`. Content goes when
    /// `.idle` outlasts the current main-actor turn.
    private func endContentIfIdleLasts() {
        Task { @MainActor [weak self] in
            guard let self, case .idle = self.state, self.content != nil else { return }
            self.endContent()
        }
    }

    private func hostRequested(_ request: NativeHostRequest) {
        switch request {
        case .chooseServer(let current):
            openServerChoice(current: current)
        case .clearCaches(let server, let account):
            onClearCaches?(server, account)
        case .exportDiagnostics:
            onExportDiagnostics?()
        }
    }

    private func openServerChoice(current: ServerKey?) {
        queuedSignIn = nil
        connectionProblem = nil
        serverDraft = SessionServerLabel.enterable(current) ?? ""
        serverChoice = SessionServerChoice(current: current)
    }

    /// Change server named the server it would replace (Android refuses this too).
    private func choosesCurrentServer(_ identity: String) -> Bool {
        guard let choice = serverChoice, let current = choice.current else { return false }
        return identity == current
    }

    private func endContent() {
        queuedSignIn = nil
        usernameDraft = ""
        onEndContent?()
        carriesContent = false
        if content != nil { content = nil }
    }
}
