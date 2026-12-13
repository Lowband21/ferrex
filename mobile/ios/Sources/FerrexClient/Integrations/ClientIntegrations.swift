import Foundation
import FerrexFoundation
import Observation
import FerrexConnectFfi

@MainActor
protocol SessionTVPhone: SessionPhone {
    func tvApproval(link: NativeTVLink?) throws -> NativeTVApproval
    func sendToTV(invite: String, progress: (@MainActor (TvSetupUpdate) -> Void)?) async throws -> TvSetupUpdate?
}

extension NativeAuthorityOwner: SessionTVPhone {}

/// Presented above the gate so remembering this device can replace the
/// current login. Every other authority change retires device operations.
enum PhonePanel: Identifiable {
    case pin(PINSetupModel)
    case tv(NativeTVApproval)
    case setup(TVSetupModel)

    var id: UUID {
        switch self {
        case .pin(let model): return model.id
        case .tv(let approval): return approval.id
        case .setup(let setup): return setup.id
        }
    }

    @MainActor func cancel() {
        switch self {
        case .pin(let model): model.cancel()
        case .tv(let approval): approval.cancel()
        case .setup(let setup): setup.cancel()
        }
    }
}

@MainActor @Observable
final class ClientIntegrations {
    private let phone: (any SessionPhone)?
    @ObservationIgnored var diagnostics: NativeDiagnostics?
    var panel: PhonePanel? {
        didSet { if oldValue?.id != panel?.id { oldValue?.cancel() } }
    }

    init(phone: (any SessionPhone)?) {
        self.phone = phone
    }

    func openPINSetup() {
        guard let phone, let grant = phone.deviceGrant else { return }
        diagnostics?.record(.pinSetup)
        let setup = PINSetupModel(phone: phone, grant: grant)
        panel = .pin(setup)
        setup.check()
    }

    @discardableResult
    func openTV(_ link: NativeTVLink? = nil) -> Bool {
        guard let phone = phone as? any SessionTVPhone,
              let approval = try? phone.tvApproval(link: link) else { return false }
        panel = .tv(approval)
        return true
    }

    func offerTVSetup(_ invite: TVSetupInvite, until deadline: ContinuousClock.Instant) -> Bool {
        guard let phone = phone as? any SessionTVPhone, let grant = phone.deviceGrant else { return false }
        diagnostics?.record(.tvSetup)
        panel = .setup(TVSetupModel(phone: phone, grant: grant, invite: invite, deadline: deadline) { [weak self] link in
            guard let self, case .setup(let current) = self.panel, current.grant == grant,
                  self.phone?.deviceGrant == grant else { return false }
            return self.openTV(link)
        })
        return true
    }

    func follow(_ state: NativeSessionState) {
        switch panel {
        case .pin(let setup):
            if !setup.follows(state) { panel = nil }
        case .tv(let approval):
            if phone?.deviceGrant != approval.grant || state.identity == nil { panel = nil }
        case .setup(let setup):
            if phone?.deviceGrant != setup.grant || state.identity == nil { panel = nil }
        case nil: break
        }
    }

    func background() {
        panel = nil
    }
}
