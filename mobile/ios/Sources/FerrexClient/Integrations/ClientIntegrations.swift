import Foundation
import FerrexFoundation
import Observation

/// Presented above the gate so remembering this device can replace the
/// current login. Every other authority change retires device operations.
enum PhonePanel: Identifiable {
    case pin(PINSetupModel)

    var id: UUID {
        switch self {
        case .pin(let model): return model.id
        }
    }

    @MainActor func cancel() {
        switch self {
        case .pin(let model): model.cancel()
        }
    }
}

@MainActor @Observable
final class ClientIntegrations {
    private let phone: (any SessionPhone)?
    var panel: PhonePanel? {
        didSet { if oldValue?.id != panel?.id { oldValue?.cancel() } }
    }

    init(phone: (any SessionPhone)?) {
        self.phone = phone
    }

    func openPINSetup() {
        guard let phone, let grant = phone.deviceGrant else { return }
        let setup = PINSetupModel(phone: phone, grant: grant)
        panel = .pin(setup)
        setup.check()
    }

    func follow(_ state: NativeSessionState) {
        switch panel {
        case .pin(let setup):
            if !setup.follows(state) { panel = nil }
        case nil: break
        }
    }

    func background() {
        panel = nil
    }
}
