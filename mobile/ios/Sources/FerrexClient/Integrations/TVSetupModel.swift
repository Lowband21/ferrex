import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation

struct TVSetupInvite: Equatable, Sendable, SensitiveSessionValue {
    fileprivate let value: String

    init?(_ raw: String) {
        guard raw.utf8.count <= 1024, raw.hasPrefix("ferrex://tv-setup/v1/"),
              validTvSetupLink(input: raw) else { return nil }
        self.value = raw
    }
}

/// The TV receives only the existing connection link, on explicit consent.
/// Its follow-up sign-in link must be reviewed separately on this login.
@MainActor @Observable
final class TVSetupModel: Identifiable {
    enum Step: Equatable { case confirm, sending, connecting, signedIn, failed, expired, closed }
    nonisolated let id = UUID()
    let grant: NativeDeviceGrant
    private let phone: any SessionTVPhone
    private let deadline: ContinuousClock.Instant
    private let handoff: @MainActor (NativeTVLink) -> Bool
    private(set) var step: Step = .confirm
    @ObservationIgnored private var invite: TVSetupInvite?
    @ObservationIgnored private var task: Task<Void, Never>?

    init(phone: any SessionTVPhone, grant: NativeDeviceGrant, invite: TVSetupInvite,
         deadline: ContinuousClock.Instant, handoff: @escaping @MainActor (NativeTVLink) -> Bool) {
        self.phone = phone
        self.grant = grant
        self.invite = invite
        self.deadline = deadline
        self.handoff = handoff
    }

    func cancel() {
        step = .closed
        invite = nil
        task?.cancel()
        task = nil
    }

    func tick() {
        guard step == .confirm || step == .sending || step == .connecting else { return }
        if phone.deviceGrant != grant { cancel() }
        else if ContinuousClock.now >= deadline {
            cancel()
            step = .expired
        }
    }

    func confirm() {
        tick()
        guard step == .confirm, let invite else { return }
        self.invite = nil
        step = .sending
        task = Task { [weak self, phone] in
            guard self?.active == true else { return }
            do {
                let update = try await phone.sendToTV(invite: invite.value) { [weak self] update in
                    guard self?.active == true, case .connecting = update else { return }
                    self?.step = .connecting
                }
                guard let self, self.active else { return }
                switch update {
                case .signIn(let authorize):
                    guard let link = NativeTVLink(authorize), link.serverID == self.grant.serverID, self.handoff(link)
                    else { self.step = .failed; return }
                case .signedIn: self.step = .signedIn
                default: self.step = .failed
                }
            } catch {
                if self?.active == true { self?.step = .failed }
            }
        }
    }

    private var active: Bool {
        tick()
        return !Task.isCancelled && (step == .sending || step == .connecting)
    }
}
