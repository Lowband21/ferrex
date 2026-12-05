import Observation
import FerrexPresentationCore
import FerrexPresentationFfi

/// The phone shell's navigation owner: one `NavigationHandle(form: .phone)`,
/// stepped in order on the main actor. Rust decides the stack, Back and
/// restore; the shell renders `view` and executes `effects`.
///
/// Views reach it through the environment:
/// `@Environment(PhoneShellModel.self) private var shell`.
///
/// Open seams (shell slice): navigation is never bound to an account yet
/// (`Bind(nil)`); binding and `Permitted` wait on typed session state (U2).
/// `effects` are recorded, not executed: Restore anchors, the `Persist`
/// envelope store (file-backed and account-scoped, not the Keychain) and Back
/// gestures belong to the shell slice. `ExitApp` is a no-op on iOS.
@MainActor
@Observable
public final class PhoneShellModel {
    /// What the shell shows; Rust publishes a new one only when it changes.
    public private(set) var view: NavView
    /// The handle's revision of `view`.
    public private(set) var revision: UInt64
    /// Work for the host from the latest step.
    public private(set) var effects: [NavEffect]

    private let handle: NavigationHandle
    private let clock: any PresentationClock

    public init(clock: any PresentationClock = HostPresentationClock()) {
        let handle = NavigationHandle(form: .phone)
        // Signed out: the first step publishes the Home root and has no effects.
        let first = handle.step(event: .bind(authority: nil), now: clock.now())
        guard let view = first.view else {
            preconditionFailure("NavigationHandle publishes its view on the first step")
        }
        self.handle = handle
        self.clock = clock
        self.view = view
        self.revision = first.revision
        self.effects = first.effects
    }

    /// A top-level destination was chosen; frames above the old root are dropped.
    public func select(_ destination: NavDestination) {
        step(.selectDestination(destination: destination, anchor: nil, focus: nil))
    }

    /// Opens `surface` above the frame `caller` names (the top frame by default).
    /// Capture `view.caller` before asynchronous work: Rust drops an open whose
    /// frame is no longer on top, so a late open after Back opens nothing.
    public func open(_ surface: Surface, under destination: NavDestination? = nil, caller: CallerToken? = nil) {
        step(.open(caller: caller ?? view.caller, surface: surface, destination: destination, anchor: nil, focus: nil))
    }

    /// The user pressed Back. Rust applies the shared Back policy (D14).
    public func back(_ source: BackSource) {
        step(.back(source: source, context: BackContext(diagnostics: false, recovery: false), anchor: nil, focus: nil))
    }

    private func step(_ event: NavEvent) {
        let result = handle.step(event: event, now: clock.now())
        revision = result.revision
        if let next = result.view {
            view = next
        }
        effects = result.effects
    }
}
