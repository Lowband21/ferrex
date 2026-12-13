import Foundation
import FerrexFoundation
import FerrexPresentationCore
import Observation

/// Native URLs are untrusted. Only connection handoff can populate the
/// server field. A content link carries no origin or account authority.
enum PhoneLink: Equatable, SensitiveSessionValue {
    case connection(String)
    case setup(TVSetupInvite)
    case approval(NativeTVLink)
    case content(NativeContentLink)

    init?(_ raw: String) {
        guard raw.utf8.count <= 32_768, !raw.isEmpty,
              raw.utf8.allSatisfy({ (33...126).contains($0) }) else { return nil }
        if let link = NativeTVLink(raw) { self = .approval(link) }
        else if let setup = TVSetupInvite(raw) { self = .setup(setup) }
        else if let link = NativeContentLink(raw) { self = .content(link) }
        else if raw.hasPrefix("ferrex://connect/v1/"), case .success(.direct(let endpoint, _)) = SessionConnectionInput.validate(raw) {
            self = .connection(endpoint)
        } else if raw.hasPrefix("https://"), case .success(.connectionCode(let link)) = SessionConnectionInput.validate(raw) {
            self = .connection(link)
        } else { return nil }
    }
}

@MainActor @Observable
final class IncomingLinks {
    enum Notice: Equatable {
        case invalid, expired, busy, connection, needsLogin, needsPassword, wrongServer, blocked
        case waiting, opening, missing, unavailable
    }
    @ObservationIgnored weak var resolver: (any ClientContentResolving)?
    @ObservationIgnored var diagnostics: NativeDiagnostics?
    @ObservationIgnored var playing: @MainActor () -> Bool = { false }
    @ObservationIgnored var presentingAction: @MainActor () -> Bool = { false }

    @ObservationIgnored var presentingLocalSheet: @MainActor () -> Bool = { false }

    /// A page's modal can outlive a resolver call. Playback has its own
    /// deferral and resumes a pending link after its cover is dismissed.
    private var isPresenting: Bool {
        panels.panel != nil || presentingAction() || (!playing() && presentingLocalSheet())
    }

    private let session: SessionModel
    private let shell: PhoneShellModel
    private let panels: ClientIntegrations
    private let now: @MainActor () -> ContinuousClock.Instant
    private(set) var notice: Notice?

    private struct Pending {
        let id = UUID()
        let link: PhoneLink
        let deadline: ContinuousClock.Instant
        var server: String?
        var bound: NativeSessionIdentity?
    }

    @ObservationIgnored private var pending: Pending?
    @ObservationIgnored private var expiryTask: Task<Void, Never>?
    @ObservationIgnored private var work: Task<Void, Never>?

    init(session: SessionModel, shell: PhoneShellModel, panels: ClientIntegrations,
         now: @escaping @MainActor () -> ContinuousClock.Instant = { .now }) {
        self.session = session
        self.shell = shell
        self.panels = panels
        self.now = now
    }

    func receive(_ raw: String) {
        clear()
        guard let link = PhoneLink(raw) else { diagnostics?.record(.linkRejected); notice = .invalid; return }
        diagnostics?.record(.linkReceived)
        guard !isPresenting, !session.isSigningOut, !session.lookingUp else { notice = .busy; return }
        let request = Pending(link: link, deadline: now().advanced(by: .seconds(120)),
                              server: session.currentServer, bound: session.state.identity)
        pending = request
        expiryTask = Task { [weak self, id = request.id, deadline = request.deadline] in
            do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return }
            guard let self, self.pending?.id == id else { return }
            self.clear(.expired)
        }
        resume()
    }

    func cancel() {
        if pending != nil { diagnostics?.record(.linkCancelled) }
        clear()
    }

    func clear(_ message: Notice? = nil) {
        if pending != nil, message != nil { diagnostics?.record(.linkRejected) }
        pending = nil
        work?.cancel()
        work = nil
        expiryTask?.cancel()
        expiryTask = nil
        notice = message
    }

    /// Called after the shell follows each session transition. Once bound,
    /// even a temporary loss of an active grant abandons a pending handoff.
    func follow(_ state: NativeSessionState) {
        guard let request = pending else { return }
        if let bound = request.bound, !matches(bound) { clear(); return }
        switch state {
        case .expired, .signedOut(_, .signedOut), .signedOut(_, .changedServer):
            clear()
            return
        case .noServer where request.server != nil:
            clear()
            return
        default: break
        }
        if let server = state.server {
            if let old = request.server, old != server { clear(.wrongServer); return }
            pending?.server = server
        }
        if request.bound == nil { pending?.bound = state.identity }
        resume()
    }

    func reviewConnection() {
        guard notice == .connection, let request = pending, case .connection(let link) = request.link else { return }
        guard request.deadline > now() else { clear(.expired); return }
        guard !session.isBusy, !isPresenting else { clear(.busy); return }
        if let bound = request.bound, !matches(bound) { clear(); return }
        clear()
        session.offerConnection(link)
    }

    /// A link waits while playback covers the shell or authenticated
    /// restoration owns the stack. It never dismisses either to force a route.
    func resume() {
        guard let request = pending else { return }
        guard now() < request.deadline else { clear(.expired); return }
        if let bound = request.bound, !matches(bound) { clear(); return }
        guard !isPresenting else { clear(.busy); return }
        guard work == nil else { return }
        if playing() { notice = .waiting; return }
        if case .connection = request.link {
            notice = session.isBusy ? .waiting : .connection
            return
        }
        guard let identity = session.state.identity else { notice = .needsLogin; return }
        guard session.serverChoice == nil else { clear(.busy); return }
        pending?.bound = identity
        switch request.link {
        case .connection: break
        case .approval(let link):
            guard identity.scope == .full else { clear(.needsPassword); return }
            guard link.serverID.uuidString.lowercased() == identity.access.serverId else { clear(.wrongServer); return }
            clear(panels.openTV(link) ? nil : .unavailable)
        case .setup(let invite):
            guard identity.scope == .full else { clear(.needsPassword); return }
            clear(panels.offerTVSetup(invite, until: request.deadline) ? nil : .unavailable)
        case .content(let link):
            guard link.serverID.uuidString.lowercased() == identity.access.serverId else { clear(.wrongServer); return }
            if case .media(let item) = link.target, let library = item.library,
               !identity.access.permittedLibraryIds.contains(library) { clear(.blocked); return }
            guard shell.view.restore == .idle else { notice = .waiting; return }
            guard let target = ClientContentTarget(link.target) else { clear(.invalid); return }
            open(target, for: identity, requestID: request.id)
        }
    }

    private func open(_ target: ClientContentTarget, for identity: NativeSessionIdentity, requestID: UUID) {
        guard let resolver, shell.scope?.authority == identity.authority else { clear(.unavailable); return }
        let caller = shell.view.caller
        notice = .opening
        work = Task { [weak self] in
            guard let self, self.current(requestID, identity) else { return }
            guard self.shell.view.caller == caller, !self.playing(), !self.isPresenting,
                  self.session.serverChoice == nil, self.shell.view.restore == .idle else {
                self.clear()
                return
            }
            do {
                let answer = try await resolver.resolveContent(target, for: identity)
                guard self.current(requestID, identity) else { return }
                guard let surface = answer, target.accepts(surface, for: identity) else {
                    self.clear(.missing)
                    return
                }
                guard self.shell.view.caller == caller, !self.playing(), !self.isPresenting,
                      self.session.serverChoice == nil, self.shell.view.restore == .idle else {
                    self.clear()
                    return
                }
                if self.shell.open(surface, caller: caller) {
                    self.diagnostics?.record(.linkOpened)
                    self.clear()
                } else { self.clear(.unavailable) }
            } catch {
                if self.current(requestID, identity) { self.clear(.unavailable) }
            }
        }
    }

    private func current(_ id: UUID, _ identity: NativeSessionIdentity) -> Bool {
        guard !Task.isCancelled, let request = pending, request.id == id else { return false }
        guard request.deadline > now() else { clear(.expired); return false }
        guard matches(identity), shell.scope?.authority == identity.authority else { clear(); return false }
        return true
    }

    private func matches(_ identity: NativeSessionIdentity) -> Bool {
        guard let active = session.state.identity else { return false }
        return identity.loginGeneration == active.loginGeneration &&
            identity.deviceSessionID == active.deviceSessionID && identity.deviceID == active.deviceID &&
            identity.scope == active.scope && LibraryScope(identity) == LibraryScope(active)
    }
}
