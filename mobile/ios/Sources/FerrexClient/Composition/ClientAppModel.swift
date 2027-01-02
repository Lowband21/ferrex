import Foundation
import FerrexFoundation
import FerrexPresentationCore

/// The composed app: one session, one navigation shell and the slices'
/// models, wired together once from a `ClientComposition`.
/// `FerrexClientRoot` presents it; integration tests drive it directly.
///
/// - The session gate's hooks (`hooks`) hear every session state: the shell
///   follows it (bind on ready, unbind and clear on sign-out), Browse binds to
///   the ready authority and forgets everything on sign-out. They also hear the
///   server's return, and what an outage left unread is read again.
/// - An admitted shell envelope is adopted by Browse once (`onAdmit`); Browse's
///   state is written back into the envelope whenever the scene leaves the
///   foreground (`saveState()`).
/// - Settings acts through `SessionModel`, so its Sign out is the session's.
/// - Detail navigates through the shell; its launch gate reads the session.
@MainActor
public final class ClientAppModel {
    public let session: SessionModel
    public let shell: PhoneShellModel
    public let account: AccountSettingsModel
    let integrations: ClientIntegrations
    let links: IncomingLinks
    let diagnostics: PhoneDiagnostics?
    /// Home, Libraries and Search; nil while no catalog is supplied.
    public let browse: BrowseStore?
    /// Detail pages' services; nil while no record or watch source is supplied.
    let detail: DetailEnvironment?
    /// The player for Play from Detail; nil without a playback owner (inert
    /// and development compositions) or without detail pages.
    let player: PlayerController?
    /// The colors and the picture of the account; nil in compositions that keep none.
    let look: LookWatch?
    let kind: ClientComposition.Kind
    /// The composition's data that follows the session, when it has one.
    private let data: (any ClientDataSession)?
    /// What the session gate reports up to the app: every state and cache clear.
    private(set) var hooks = SessionGateHooks()
    private let connection: SessionConnectionIndicator
    private let rootStack: AccountRootStack
    private var started = false
    private var verifiedLogin: AccountSettingsModel.AccountBinding?

    /// The model this process presents, built once and started before the
    /// first frame renders (so a returning user never sees the connection
    /// screen flash before Loading).
    public static let launched: ClientAppModel = {
        let app = ClientAppModel(composition: .forLaunch())
        app.start()
        return app
    }()

    /// Which composition built it (`live`, `inert` or `development`).
    public var compositionName: String { kind.rawValue }

    init(composition: ClientComposition) {
        kind = composition.kind
        let runtime = composition.makeRuntime()
        let session = SessionModel(runtime: runtime)
        let diagnostics = composition.makeDiagnostics?()
        self.diagnostics = diagnostics
        session.diagnostics = diagnostics?.log
        look = composition.looks.map { files in
            LookWatch(files: files, send: { [weak session] request in
                guard let session else { throw NativeRequestError.stale }
                return try await session.send(request, recorded: false)
            })
        }
        let data = composition.makeData(session)
        self.data = data.session
        let shell = PhoneShellModel(clock: composition.clock, store: composition.shellStore,
                                    restoreReader: composition.restoreReader ?? data.features)
        let integrations = ClientIntegrations(phone: runtime.phone)
        self.integrations = integrations
        let links = IncomingLinks(session: session, shell: shell, panels: integrations)
        self.links = links
        let owner = data.detailRecords != nil && data.detailWatch != nil ? composition.makePlayback(runtime) : nil
        var settings = AccountSettingsDependencies(
            preferences: composition.preferences, session: SessionAccountSettingsSession(session: session),
            account: data.account, profile: data.features, devices: data.features, signIns: data.features,
            administration: data.features, playerOrientationEnabled: owner != nil)
        settings.server = data.features
        if let diagnostics {
            settings.diagnostics = diagnostics
            integrations.diagnostics = diagnostics.log
            links.diagnostics = diagnostics.log
            session.onExportDiagnostics = { [weak integrations] in integrations?.openDiagnostics() }
        }
        if runtime.phone != nil {
            settings.openPINSetup = { [weak integrations] in integrations?.openPINSetup() }
        }
        if runtime.phone is any SessionTVPhone {
            settings.openTVAuthorization = { [weak integrations] in _ = integrations?.openTV() }
        }
        let account = AccountSettingsModel(dependencies: settings)
        diagnostics?.onExportExpired = { [weak account] file in
            account?.finishShare(DiagnosticsExport(url: file))
        }
        let openDiagnostics: @MainActor () -> Void = { [weak shell, weak account] in
            shell?.select(.account)
            account?.path = [.appAndConnection, .diagnostics]
        }
        self.session = session
        self.shell = shell
        self.account = account
        if let catalog = data.catalog {
            browse = BrowseStore(catalog: catalog, home: data.home, search: data.search,
                                 images: data.browseImages ?? UnavailableBrowseImages(), playback: nil,
                                 recovery: ClientBrowseRecovery(session: session, openDiagnostics: openDiagnostics))
            browse?.features = data.features
            data.features?.channelHome = browse?.home
        } else {
            browse = nil
        }
        if let records = data.detailRecords, let watch = data.detailWatch {
            let readiness = SessionDetailReadiness(session: session, playback: owner)
            let send: ClientRequestSend = { [weak session] request in
                guard let session else { throw NativeRequestError.stale }
                return try await session.send(request)
            }
            let player = owner.map {
                PlayerController(owner: $0, readiness: readiness, send: send, clock: composition.clock, layers: shell,
                                 records: records, preferences: composition.preferences, storyData: data.features?.data)
            }
            if let player {
                let clock = composition.clock
                let time: @MainActor () -> UInt64 = { clock.now().monoUs }
                let link = WatchPartyLink(now: time, identity: { [weak session] in
                    guard case .ready(let identity) = session?.state else { return nil }
                    return identity
                }, dial: { [weak session] request in
                    guard let session else { throw NativeRequestError.stale }
                    return try session.openWebSocket(request)
                })
                player.party = WatchParty(player: player, records: records, link: link, now: time,
                                          caller: { [weak shell] in shell?.view.caller })
            }
            let playback: any DetailPlaybackRequesting
            if let player { playback = player } else { playback = UnavailableDetailPlayer() }
            var changes = data.detailChanges
            if changes == nil, let player { changes = player.changes }
            detail = DetailEnvironment(services: DetailServices(
                records: records, watch: watch, playback: playback,
                navigator: ShellDetailNavigator(shell: shell), readiness: readiness,
                recovery: ClientDetailRecovery(session: session, openDiagnostics: openDiagnostics),
                saving: data.features?.collectionWriter == nil ? nil : data.features,
                clock: composition.clock, changes: changes), images: data.detailImages)
            self.player = player
        } else {
            detail = nil
            player = nil
        }
        connection = SessionConnectionIndicator(session: session)
        rootStack = AccountRootStack(account: account)
        browse?.catalogPlayer = player
        player?.libraryStore = browse
        player?.party?.catalogStore = browse
        shell.playback = player
        shell.connection = connection
        shell.rootStack = rootStack
        shell.menu = browse
        shell.onAdmit = { [weak self] envelope in self?.browse?.adopt(envelope) }
        if let server = data.suggestedServer, session.serverDraft.isEmpty { session.serverDraft = server }
        session.onEndContent = { [weak self] in self?.endPrivateActivity() }
        links.resolver = self
        links.playing = { [weak self] in self?.player?.presented ?? false }
        links.presentingAction = { [weak self] in
            guard let self else { return true }
            return self.player?.party?.showing == true || self.browse?.features?.saveTarget != nil || self.account.isConfirming ||
                self.account.isConfirmingDiagnosticsClear || self.account.diagnosticsPanel.isBusy ||
                self.account.diagnosticsExport != nil
        }
        hooks = SessionGateHooks(
            stateChanged: { [weak self] state in self?.follow(state) },
            clearCaches: { [weak self] server, account in self?.clearCaches(server: server, account: account) },
            restored: { [weak self] in self?.restored() })
    }

    /// Connects the hooks (the shell follows the state at once) and starts
    /// the session once. The inert runtime starts nothing.
    public func start() {
        guard !started else { return }
        started = true
        session.attach(hooks)
        session.start()
    }

    /// Resolve a parsed destination for the active login. The caller still
    /// owns its original shell token and decides whether to navigate.
    func resolveContent(_ target: ClientContentTarget, for identity: NativeSessionIdentity) async throws -> Surface? {
        guard let features = browse?.features, let binding = features.data?.readBinding else {
            throw NativeRequestError.notReady
        }
        let result = try await features.resolveContent(target, for: identity)
        // A cache clear can replace the binding without changing the login.
        guard features.data?.readBinding == binding else { throw NativeRequestError.stale }
        return result
    }

    /// Follows one session state: the data first, then Browse, so an envelope
    /// the shell admits while binding finds both bound to the same account.
    func follow(_ state: NativeSessionState) {
        // The shell can still be clearing the old login's saved frames
        // while a link received after sign-out waits for a new sign-in.
        // Use the actual session transition for private phone activity.
        switch state {
        case .ready:
            if verifiedLogin != account.accountBinding { resetDiagnostics() }
            verifiedLogin = account.accountBinding
            account.bindAccountIfNeeded()
        case .signedOut(_, .noSession), .noServer:
            if shell.scope != nil || verifiedLogin != nil { endPrivateActivity() }
        case .signedOut, .expired:
            endPrivateActivity()
        case .idle, .connecting, .authenticating, .failed:
            // Retire confirmations and delayed device edits until the owner
            // verifies access again. A reconnect can keep the recording.
            if verifiedLogin != nil { account.endAccount() }
        }
        integrations.follow(state)
        look?.follow(state)
        data?.follow(state)
        let phase = ShellSessionPhase(state)
        switch phase {
        case .ready(let scope):
            if let previous = shell.scope, !previous.hasSameAccess(as: scope) {
                browse?.signOut()
                player?.follow(.signedOut)
            }
            browse?.bind(scope.authority)
            browse?.search?.permittedLibraries = Set(scope.permittedLibraries)
        case .pending:
            if case .failed(let failure) = state, failure.withdrawsContent {
                browse?.signOut()
                player?.follow(.signedOut)
                shell.suspendAccess()
            }
        case .signedOut:
            browse?.signOut()
        }
        shell.follow(phase)
        player?.follow(phase)
        if case .ready = phase { player?.diagnostics = diagnostics?.log }
        links.follow(state)
        diagnostics?.log.session(state)
    }

    /// The server is back in the same session: what outlives its page reads
    /// again what the outage left unread. Pages do it themselves (`onServerReturn`).
    private func restored() {
        browse?.restored()
        player?.cut.restored()
        Task { await account.restored() }
    }

    private func resetDiagnostics() {
        // Tearing down the previous player's layer can publish a final stop.
        // Reattach only after the new session's shell and player are bound.
        player?.diagnostics = nil
        account.closeDiagnostics()
        if case .diagnostics = integrations.panel { integrations.panel = nil }
        diagnostics?.resetRecording()
    }

    private func endPrivateActivity() {
        player?.party?.reset()
        verifiedLogin = nil
        account.endAccount()
        links.clear()
        integrations.panel = nil
        resetDiagnostics()
    }

    /// The scene is leaving the foreground: Browse's part of the envelope
    /// (library selections, layouts, viewports, the search draft) is written
    /// into the shell's, then the shell saves.
    public func saveState() {
        if let browse, let current = shell.envelope {
            let updated = browse.envelope(updating: current)
            shell.changeEnvelope { $0 = ShellEnvelopeDraft(updated) }
        }
        shell.saveState()
    }

    /// The owner cleared its resume cache for this scope; the data clears its
    /// library and artwork caches for the same scope.
    private func clearCaches(server: ServerKey, account: AccountKey?) {
        data?.clearCaches(server: server, account: account)
    }
}

extension ClientAppModel: ClientContentResolving {}
