import Foundation
import Observation
import FerrexFoundation
import FerrexPresentationCore

/// A page above the Account hub. Like Android's account workspace, the pages
/// are one stack owned by the model: every page returns to the page that
/// opened it, and another account starts again at the hub.
public enum SettingsRoute: Hashable, Sendable {
    case profile
    case devices
    case sessions
    case appAndConnection
    case diagnostics
    case about
    /// A `ThirdPartyNotice` by id.
    case notice(String)
    /// How the server is, who is watching and what it does.
    case server
    case administration(AdministrationPage)
}

/// Administration entries, shown only to accounts allowed to use them.
public enum AdministrationPage: String, Hashable, Sendable, CaseIterable {
    case users, roles, security, libraries

    /// One of these opens the page.
    var rights: [String] {
        switch self {
        case .users: ["users:read"]
        case .roles: ["users:manage_roles"]
        case .security: ["server:read_settings"]
        case .libraries: AccountPermissions.libraries
        }
    }
}

public enum AccountOverviewState: Equatable, Sendable {
    case idle
    case loading
    case loaded(AccountOverview)
    /// This build has no account service (seam U4).
    case unavailable
    case failed
}

/// Android `SubtitlePreferenceControls`' state.
public struct SubtitlePreferenceState: Equatable, Sendable {
    public var mode: AccountSubtitleMode?
    public var pending = false
    public var message: String?
    /// This build has no account service (seam U4).
    public var unavailable = false

    public init() {}
}

/// A destructive action waiting for the user's confirmation.
public struct SettingsConfirmation: Equatable, Sendable {
    public enum Action: Equatable, Sendable {
        case connection(ConnectionActionKind)
        case clearLibraryData
    }

    public let action: Action
    public let title: String
    public let message: String
    public let confirmLabel: String
}

/// What the Account destination is built from. Integration supplies the live
/// session; everything else defaults to this build's implementation or to an
/// explicit seam.
@MainActor
public struct AccountSettingsDependencies {
    public var preferences: any FerrexPreferenceStore
    /// The signed-in session; nil until the Session slice is wired in.
    public var session: (any AccountSettingsSession)?
    public var account: any AccountServiceSource
    public var library: (any SettingsLibrarySource)?
    /// Server-backed pages; each page says it is not available while its
    /// source is nil (seam U4).
    public var profile: (any AccountProfileSource)?
    public var devices: (any AccountDevicesSource)?
    public var signIns: (any AccountSignInsSource)?
    public var administration: (any AdministrationSource)?
    /// The server itself, for those who look after it.
    var server: (any ServerSource)?
    public var diagnostics: any DiagnosticsSource
    public var build: AppBuildInfo
    public var notices: [ThirdPartyNotice]
    /// Device actions are available only with a current password login.
    public var openPINSetup: (@MainActor () -> Void)?
    public var openTVAuthorization: (@MainActor () -> Void)?
    /// The player reads the orientation preference. Until a player does (the
    /// player slice, which also brings the lock control), the choice is not
    /// offered: a control that changes nothing is never shown as finished.
    public var playerOrientationEnabled: Bool

    public init(preferences: any FerrexPreferenceStore = UserDefaultsPreferenceStore(),
                session: (any AccountSettingsSession)? = nil,
                account: any AccountServiceSource = UnavailableAccountService(),
                library: (any SettingsLibrarySource)? = nil,
                profile: (any AccountProfileSource)? = nil,
                devices: (any AccountDevicesSource)? = nil,
                signIns: (any AccountSignInsSource)? = nil,
                administration: (any AdministrationSource)? = nil,
                diagnostics: any DiagnosticsSource = UnavailableDiagnosticsSource(),
                build: AppBuildInfo = .main,
                notices: [ThirdPartyNotice] = ThirdPartyNotice.bundled(),
                openPINSetup: (@MainActor () -> Void)? = nil,
                openTVAuthorization: (@MainActor () -> Void)? = nil,
                playerOrientationEnabled: Bool = false) {
        self.preferences = preferences
        self.session = session
        self.account = account
        self.library = library
        self.profile = profile
        self.devices = devices
        self.signIns = signIns
        self.administration = administration
        self.diagnostics = diagnostics
        self.build = build
        self.notices = notices
        self.openPINSetup = openPINSetup
        self.openTVAuthorization = openTVAuthorization
        self.playerOrientationEnabled = playerOrientationEnabled
    }
}

/// The Account destination's state: the page stack, account-backed values,
/// device preferences, recovery actions and diagnostics.
///
/// Integration creates one and injects it with `.environment(model)`;
/// `AccountRoot` reads it from the environment, so the page stack survives
/// switching destinations. Without one, `AccountRoot` shows this build's
/// device-local settings and says sign-in is not connected.
@MainActor
@Observable
public final class AccountSettingsModel {
    public var path: [SettingsRoute] = []
    public private(set) var overview: AccountOverviewState = .idle
    /// The last refresh failed while a loaded overview stays on screen.
    public private(set) var overviewRefreshFailed = false
    /// The last read of the overview got no usable answer. A refusal is one.
    @ObservationIgnored private var overviewUnread = false
    /// The subtitle preference is not known since its last request failed.
    @ObservationIgnored private var subtitlesUnread = false
    public private(set) var subtitles = SubtitlePreferenceState()
    public private(set) var diagnosticsPanel = DiagnosticsPanelState()
    public private(set) var diagnosticsRecorded: DiagnosticsRecordedSummary?
    /// A prepared diagnostics bundle for the share sheet; cleared when it closes.
    public var diagnosticsExport: DiagnosticsExport? {
        didSet {
            if let oldValue, oldValue != diagnosticsExport {
                diagnostics.discardExport(oldValue.url)
                // SwiftUI can dismiss by clearing the item before UIKit
                // completes. A separate clear action may still be running.
                if diagnosticsExport == nil { diagnosticsPanel.exportStatus = .idle }
            }
        }
    }
    @ObservationIgnored private var diagnosticsGeneration = UUID()
    public var confirmation: SettingsConfirmation?

    public let preferences: any FerrexPreferenceStore
    public let session: (any AccountSettingsSession)?
    public let account: any AccountServiceSource
    public let library: (any SettingsLibrarySource)?
    public let profileSource: (any AccountProfileSource)?
    public let devicesSource: (any AccountDevicesSource)?
    public let signInsSource: (any AccountSignInsSource)?
    public let administrationSource: (any AdministrationSource)?
    private let serverSource: (any ServerSource)?
    /// This login's look at the server, for the Server page and the sign on the way to it. Nobody
    /// knows yet whether the account may look after the server: the server says so.
    private(set) var server: ServerWatch?
    public let diagnostics: any DiagnosticsSource
    public let build: AppBuildInfo
    public let notices: [ThirdPartyNotice]
    public let playerOrientationEnabled: Bool
    private let openPINSetup: (@MainActor () -> Void)?
    private let openTVAuthorization: (@MainActor () -> Void)?

    @ObservationIgnored private var bound = false
    @ObservationIgnored private var boundScope: AccountBinding?
    @ObservationIgnored private var accountVisit: UInt64 = 0
    @ObservationIgnored private var overviewRequest: UInt64 = 0
    /// Bumped by every subtitle load and save; only the newest writes the state.
    @ObservationIgnored private var subtitleRequest: UInt64 = 0

    public init(dependencies: AccountSettingsDependencies = AccountSettingsDependencies()) {
        preferences = dependencies.preferences
        session = dependencies.session
        account = dependencies.account
        library = dependencies.library
        profileSource = dependencies.profile
        devicesSource = dependencies.devices
        signInsSource = dependencies.signIns
        administrationSource = dependencies.administration
        serverSource = dependencies.server
        diagnostics = dependencies.diagnostics
        build = dependencies.build
        notices = dependencies.notices
        playerOrientationEnabled = dependencies.playerOrientationEnabled
        openPINSetup = dependencies.openPINSetup
        openTVAuthorization = dependencies.openTVAuthorization
    }

    // MARK: Account

    /// The verified account's preference scope; nil unless the session is ready.
    public var accountScope: AccountPreferenceScope? {
        session?.state.identity.map { AccountPreferenceScope($0) }
    }

    /// Device preferences follow the account. Pages and outstanding answers
    /// also belong to one login and access policy, even for that same account.
    /// A scan changes the catalog revision without ending a device edit.
    /// A new sign-in or a change of permitted libraries ends the edit.
    struct AccountBinding: Hashable, Sendable, SensitiveSessionValue {
        let preferences: AccountPreferenceScope
        let epoch: UInt64
        let serverID: String
        let device: UUID
        let deviceSession: UUID
        let access: NativeSessionScope
        let policyRevision: Int64
        let accountID: String
        let permitted: Set<String>
        let login: UUID?
    }

    var accountBinding: AccountBinding? {
        guard let identity = session?.state.identity else { return nil }
        return AccountBinding(preferences: AccountPreferenceScope(identity), epoch: identity.authority.epoch,
                              serverID: ClientCoreReads.canonical(identity.access.serverId), device: identity.deviceID,
                              deviceSession: identity.deviceSessionID, access: identity.scope,
                              policyRevision: identity.access.policyRevision,
                              accountID: ClientCoreReads.canonical(identity.access.accountId),
                              permitted: Set(identity.access.permittedLibraryIds.compactMap(LibraryIdentity.canonical)),
                              login: identity.loginGeneration)
    }

    public var isSignedIn: Bool { accountScope != nil }
    public var canManageAccount: Bool { session?.state.identity?.scope == .full }

    /// The hub's title: the account's display name once known.
    public var title: String {
        guard case .loaded(let overview) = overview else { return "Account" }
        if let name = overview.displayName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            return name
        }
        return overview.username
    }

    public var serverLabel: String? { SettingsServerLabel.text(for: session?.state.server) }

    /// One line on the session for the hub; nil while signed in.
    public var statusText: String? {
        guard let session else { return DiagnosticsSummaryPresenter.notConnected + "." }
        if session.state.identity?.scope == .playback {
            return "Signed in with a PIN for viewing. Sign out and use your password to manage your account or sign in to a TV."
        }
        if session.state.identity != nil { return nil }
        return session.connection?.status.short ?? DiagnosticsSummaryPresenter.sessionText(session.state)
    }

    /// What this login may do; nil until the server has told it. A PIN login
    /// manages nothing.
    public var permissions: AccountPermissions? {
        guard canManageAccount, case .loaded(let overview) = overview else { return nil }
        return overview.permissions
    }

    /// The administration entries this account may use (Android
    /// `PhoneAccountWorkspace`'s gating).
    public var administrationPages: [AdministrationPage] {
        guard let permissions else { return [] }
        return AdministrationPage.allCases.filter { permissions.allowsAny($0.rights) }
    }

    /// The Server page is there for whoever may see a part of it.
    public var showsServer: Bool {
        server != nil && permissions?.allowsAny(AccountPermissions.server) == true
    }

    public var canOpenPINSetup: Bool { openPINSetup != nil && canManageAccount }

    public func openPINSetupFlow() {
        guard canOpenPINSetup else { return }
        openPINSetup?()
    }

    public var canOpenTVAuthorization: Bool { openTVAuthorization != nil && canManageAccount }

    /// The server's device-session id for this iPhone (U3), which marks
    /// "This device" on the Devices page.
    public var deviceSessionID: UUID? { session?.state.identity?.deviceSessionID }

    /// A management page is valid only under the same full login.
    public func accountFence() -> @MainActor () -> Bool {
        let binding = accountBinding
        let visit = accountVisit
        return { [weak self] in
            guard let self, let binding, binding.access == .full else { return false }
            // A library scan does not replace this login. Ending the account
            // invalidates the page even if a new connection reuses its epoch.
            return visit == self.accountVisit && binding == self.accountBinding
        }
    }

    /// After a password change or removing this iPhone: the lifecycle's own
    /// Sign out, when it lists one.
    public func signInAgain() {
        guard enabledAction(.signOut) != nil else { return }
        session?.perform(.signOut)
    }

    public func openTVAuthorizationFlow() {
        guard canOpenTVAuthorization else { return }
        openTVAuthorization?()
    }

    /// Keeps the workspace with one account: when the account changes (or
    /// signs out), the stack returns to the hub and nothing of the previous
    /// account's stays. Then refreshes the overview.
    public func bindCurrentAccount() async {
        bindAccountIfNeeded()
        await loadOverview()
    }

    func bindAccountIfNeeded() {
        let scope = accountBinding
        guard !bound || scope != boundScope else { return }
        endAccount()
        bound = true
        boundScope = scope
        if let serverSource, canManageAccount {
            server = ServerWatch(source: serverSource, origin: session?.state.server, isCurrent: accountFence())
        }
    }

    func endAccount() {
        accountVisit &+= 1
        bound = false
        boundScope = nil
        overviewRequest &+= 1
        subtitleRequest &+= 1
        path = []
        server = nil
        overview = .idle
        overviewRefreshFailed = false
        overviewUnread = false
        subtitles = SubtitlePreferenceState()
        subtitlesUnread = false
        confirmation = nil
    }

    /// The server is back in the same session: what its last read left
    /// unanswered is read again. A choice that was not saved is not sent again.
    func restored() async {
        if overviewUnread { await loadOverview() }
        if subtitlesUnread { await loadSubtitleMode() }
    }

    public func loadOverview() async {
        overviewUnread = false
        overviewRequest &+= 1
        let request = overviewRequest
        guard let scope = accountBinding else {
            overview = .idle
            return
        }
        if case .loaded = overview {} else { overview = .loading }
        do {
            let loaded = try await account.overview()
            guard scope == accountBinding, request == overviewRequest else { return }
            overview = .loaded(loaded)
            overviewRefreshFailed = false
        } catch AccountServiceError.denied {
            guard scope == accountBinding, request == overviewRequest else { return }
            overview = .failed
            overviewRefreshFailed = false
        } catch AccountServiceError.unavailable {
            guard scope == accountBinding, request == overviewRequest else { return }
            overview = .unavailable
        } catch is CancellationError {
            return
        } catch {
            guard scope == accountBinding, request == overviewRequest else { return }
            // A failed refresh (offline pull) keeps what loaded, Administration
            // included, and says so; only a first load fails outright.
            overviewUnread = true
            if case .loaded = overview {
                overviewRefreshFailed = true
            } else {
                overview = .failed
            }
        }
    }

    // MARK: Subtitles (account-backed)

    public func loadSubtitleMode() async {
        guard let scope = accountBinding else {
            subtitles = SubtitlePreferenceState()
            return
        }
        subtitleRequest &+= 1
        let request = subtitleRequest
        subtitles.pending = true
        subtitles.message = nil
        subtitlesUnread = false
        defer { if scope == accountBinding, request == subtitleRequest { subtitles.pending = false } }
        do {
            let mode = try await account.subtitleMode()
            guard scope == accountBinding, request == subtitleRequest else { return }
            subtitles.unavailable = false
            subtitles.mode = mode
            if mode == nil { subtitles.message = "Subtitle preferences require an updated server." }
        } catch AccountServiceError.unavailable {
            guard scope == accountBinding, request == subtitleRequest else { return }
            subtitles.unavailable = true
            subtitles.mode = nil
        } catch is CancellationError {
            return
        } catch {
            guard scope == accountBinding, request == subtitleRequest else { return }
            subtitles.message = "Could not load subtitle preferences."
            subtitlesUnread = error as? AccountServiceError != .denied
        }
    }

    /// Saves `mode`; only a confirmed answer changes the selection.
    public func selectSubtitleMode(_ mode: AccountSubtitleMode) async {
        guard let scope = accountBinding, !subtitles.pending, subtitles.mode != nil else { return }
        subtitleRequest &+= 1
        let request = subtitleRequest
        subtitles.pending = true
        subtitles.message = nil
        defer { if scope == accountBinding, request == subtitleRequest { subtitles.pending = false } }
        do {
            let saved = try await account.setSubtitleMode(mode)
            guard scope == accountBinding, request == subtitleRequest else { return }
            if saved == mode {
                subtitles.mode = saved
            } else {
                subtitles.message = "The preference was not confirmed. Refresh to check."
            }
        } catch is CancellationError {
            return
        } catch {
            guard scope == accountBinding, request == subtitleRequest else { return }
            subtitles.mode = nil
            subtitles.message = "Could not save subtitle preferences. Refresh to check."
            subtitlesUnread = error as? AccountServiceError != .denied
        }
    }

    // MARK: Player orientation (this device)

    public var playerOrientation: PlayerOrientationPreference {
        preferences.value(SettingsPreferenceKeys.playerOrientation)
    }

    public func choosePlayerOrientation(_ choice: PlayerOrientationChoice) {
        preferences.set(playerOrientation.choosing(choice), for: SettingsPreferenceKeys.playerOrientation)
    }

    // MARK: The next episode (this device)

    public var autoplaysNextEpisode: Bool { preferences.value(SettingsPreferenceKeys.autoplayNextEpisode) }

    public func autoplayNextEpisode(_ on: Bool) {
        preferences.set(on, for: SettingsPreferenceKeys.autoplayNextEpisode)
    }

    // MARK: Mobile data (this device)

    /// The most bits a second that playback may take of it.
    public var mobileDataLimit: UInt64? { preferences.value(SettingsPreferenceKeys.mobileDataLimit) }

    public func chooseMobileDataLimit(_ bitsPerSecond: UInt64?) {
        preferences.set(bitsPerSecond, for: SettingsPreferenceKeys.mobileDataLimit)
    }

    // MARK: Connection (the shared lifecycle's recovery actions)

    /// The lifecycle's actions in its order, except Sign out (on the hub) and
    /// Quit (iOS apps cannot quit; the app never enables it).
    public var connectionActions: [ConnectionAction] {
        (session?.connection?.actions ?? []).filter { $0.kind != .signOut && $0.kind != .quit }
    }

    public var signOutAction: ConnectionAction? {
        session?.connection?.actions.first { $0.kind == .signOut }
    }

    public var connectionStatus: String? { session?.connection?.status.short }

    /// Takes a listed, enabled action. Signing out, changing server and
    /// resetting the connection ask first, as Android's account pages do.
    public func request(_ kind: ConnectionActionKind) {
        guard let action = enabledAction(kind) else { return }
        switch kind {
        case .signOut:
            confirmation = SettingsConfirmation(action: .connection(kind), title: "Sign out?",
                                                message: action.detail.en, confirmLabel: action.label.en)
        case .changeServer:
            confirmation = SettingsConfirmation(action: .connection(kind), title: "Change server?",
                                                message: "You will leave this account and choose a server.",
                                                confirmLabel: action.label.en)
        case .resetConnection:
            confirmation = SettingsConfirmation(action: .connection(kind), title: "Reset connection?",
                                                message: "You will need to enter the server address and sign in again.",
                                                confirmLabel: action.label.en)
        case .clearCache:
            // On iOS the cache holds this iPhone's only record of where each title
            // stopped (no server progress yet), so clearing it is not harmless.
            confirmation = SettingsConfirmation(
                action: .connection(kind), title: "Clear cache?",
                message: action.detail.en + " Where you stopped watching on this iPhone is removed too.",
                confirmLabel: action.label.en)
        case .quit:
            return
        default:
            session?.perform(kind)
        }
    }

    /// Runs a confirmed action, if it still applies.
    public func confirm(_ confirmed: SettingsConfirmation) {
        if confirmation == confirmed { confirmation = nil }
        switch confirmed.action {
        case .connection(let kind):
            guard enabledAction(kind) != nil else { return }
            session?.perform(kind)
        case .clearLibraryData:
            guard library?.canClearSelected == true else { return }
            library?.clearSelected()
        }
    }

    public func cancelConfirmation() {
        confirmation = nil
    }

    /// Whether a confirmation is showing; setting false cancels it.
    public var isConfirming: Bool {
        get { confirmation != nil }
        set { if !newValue { cancelConfirmation() } }
    }

    private func enabledAction(_ kind: ConnectionActionKind) -> ConnectionAction? {
        session?.connection?.actions.first { $0.kind == kind && $0.availability == .enabled }
    }

    // MARK: Library data

    public var libraryStatus: SettingsLibraryStatus? { library?.status }

    public func refreshLibrary() {
        library?.refresh()
    }

    public func requestClearLibraryData() {
        guard library?.canClearSelected == true else { return }
        confirmation = SettingsConfirmation(
            action: .clearLibraryData, title: "Clear downloaded library data?",
            message: "Saved collections and server media stay on the server. Use Refresh library to download the information again.",
            confirmLabel: "Clear")
    }

    // MARK: Diagnostics

    public func refreshDiagnostics() async {
        let current = diagnosticsGeneration
        let summary = await diagnostics.recordedSummary()
        if current == diagnosticsGeneration, !Task.isCancelled { diagnosticsRecorded = summary }
    }

    /// Leaving this page or ending a login cancels pending preparation as
    /// well as a prepared share. Late completions cannot present another file.
    public func closeDiagnostics() {
        diagnosticsGeneration = UUID()
        diagnostics.cancelExport()
        diagnosticsExport = nil
        diagnosticsRecorded = nil
        diagnosticsPanel = DiagnosticsPanelState()
    }

    public func finishShare(_ export: DiagnosticsExport) {
        if diagnosticsExport == export { diagnosticsExport = nil }
    }

    public func exportDiagnostics() async {
        guard !Task.isCancelled, let job = beginExportDiagnostics() else { return }
        await withTaskCancellationHandler {
            await job.value
        } onCancel: { job.cancel() }
    }

    /// Capture the page at the button tap. Sign-out or dismissal can run
    /// before the main actor starts the task that takes the snapshot.
    @discardableResult
    func beginExportDiagnostics() -> Task<Void, Never>? {
        guard diagnostics.isAvailable, !diagnosticsPanel.isBusy, diagnosticsExport == nil,
              !diagnosticsPanel.clearConfirmationVisible else { return nil }
        let current = diagnosticsGeneration
        diagnosticsPanel = diagnosticsPanel.reduced(.exportStarted)
        return Task { [weak self] in
            await self?.prepareExport(current)
        }
    }

    private func prepareExport(_ current: UUID) async {
        guard current == diagnosticsGeneration else { return }
        guard !Task.isCancelled else {
            diagnosticsPanel = DiagnosticsPanelState()
            return
        }
        do {
            let file = try await diagnostics.exportBundle()
            guard current == diagnosticsGeneration, !Task.isCancelled else {
                diagnostics.discardExport(file)
                if current == diagnosticsGeneration { diagnosticsPanel = DiagnosticsPanelState() }
                return
            }
            guard DiagnosticsExport.accepts(file) else {
                diagnostics.discardExport(file)
                throw DiagnosticsSourceError.unavailable
            }
            diagnosticsPanel = diagnosticsPanel.reduced(.exportSucceeded(fileName: NativeDiagnosticExports.fileName))
            diagnosticsExport = DiagnosticsExport(url: file)
        } catch {
            guard current == diagnosticsGeneration else { return }
            if Task.isCancelled {
                diagnosticsPanel = DiagnosticsPanelState()
                return
            }
            diagnosticsPanel = diagnosticsPanel.reduced(.exportFailed(""))
        }
        await refreshDiagnostics()
    }

    public func requestClearDiagnostics() {
        guard diagnostics.isAvailable, !diagnosticsPanel.isBusy else { return }
        diagnosticsPanel = diagnosticsPanel.reduced(.clearRequested)
    }

    public func cancelClearDiagnostics() {
        diagnosticsPanel = diagnosticsPanel.reduced(.clearCancelled)
    }

    /// Whether the clear-diagnostics confirmation is showing; setting false cancels it.
    public var isConfirmingDiagnosticsClear: Bool {
        get { diagnosticsPanel.clearConfirmationVisible }
        set { if !newValue { cancelClearDiagnostics() } }
    }

    public func confirmClearDiagnostics() async {
        guard !Task.isCancelled, let job = beginClearingDiagnostics() else { return }
        await withTaskCancellationHandler {
            await job.value
        } onCancel: { job.cancel() }
    }

    /// Accept the action synchronously, before SwiftUI dismisses the alert
    /// and sets its presentation binding to false.
    @discardableResult
    func beginClearingDiagnostics() -> Task<Void, Never>? {
        guard diagnostics.isAvailable, !diagnosticsPanel.isBusy, diagnosticsPanel.clearConfirmationVisible else { return nil }
        let current = diagnosticsGeneration
        diagnosticsPanel = diagnosticsPanel.reduced(.clearStarted)
        return Task { [weak self] in
            guard let self, self.diagnosticsGeneration == current else { return }
            guard !Task.isCancelled else {
                self.diagnosticsPanel.clearStatus = .idle
                return
            }
            self.diagnosticsExport = nil
            await self.clearDiagnostics(current)
        }
    }

    private func clearDiagnostics(_ current: UUID) async {
        do {
            try await diagnostics.clearDiagnostics()
            guard current == diagnosticsGeneration else { return }
            diagnosticsPanel = diagnosticsPanel.reduced(.clearSucceeded)
        } catch {
            guard current == diagnosticsGeneration else { return }
            diagnosticsPanel = diagnosticsPanel.reduced(.clearFailed(""))
        }
        await refreshDiagnostics()
    }

    public func diagnosticsRows(device: SettingsDeviceSummary) -> [DiagnosticsSummaryRow] {
        DiagnosticsSummaryPresenter.rows(build: build, device: device, state: session?.state,
                                         connection: session?.connection, recorded: diagnosticsRecorded)
    }

    // MARK: Pages

    public func open(_ route: SettingsRoute) {
        switch route {
        case .profile, .devices, .sessions: guard canManageAccount else { return }
        case .server: guard showsServer else { return }
        case .administration(let page): guard administrationPages.contains(page) else { return }
        default: break
        }
        path.append(route)
    }

    public func back() {
        if !path.isEmpty { path.removeLast() }
    }

    /// Ferrex's own notice or one of the bundled notices.
    public func notice(id: String) -> ThirdPartyNotice? {
        if id == ThirdPartyNotice.ferrex.id { return .ferrex }
        return notices.first(where: { $0.id == id })
    }
}
