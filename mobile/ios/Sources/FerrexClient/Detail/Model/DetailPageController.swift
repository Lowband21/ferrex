import FerrexPresentationCore
import FerrexPresentationFfi

/// One detail surface's shared `DetailPageHandle` (D17, I2), the iOS twin of
/// Android's `DetailPageSession`.
///
/// The host shows it the facts behind the actions it renders; a tap steps
/// `Activate` with the revision of the view it was rendered from. Rust returns
/// the action's effect only when that view is still current and the action is
/// enabled there, so a tap on a stale view, a disabled action or an absent one
/// does nothing.
@MainActor
final class DetailPageController {
    private let handle = DetailPageHandle()
    private let clock: any PresentationClock
    private var shown: DetailFacts?

    /// The revision of `view`.
    private(set) var revision: UInt64 = 0
    /// The latest view Rust published.
    private(set) var view: DetailPageView?

    init(clock: any PresentationClock) {
        self.clock = clock
    }

    /// Applies one event and keeps the view and revision Rust publishes.
    @discardableResult
    func step(_ event: DetailPageEvent) -> DetailPageStep {
        let step = handle.step(event: event, now: clock.now())
        revision = step.revision
        if let next = step.view {
            view = next
        }
        if case .show(let facts) = event {
            shown = facts
        }
        return step
    }

    /// Shows `facts`; Rust is stepped only when they changed.
    func show(_ facts: DetailFacts) {
        guard facts != shown else { return }
        step(.show(facts: facts))
    }

    /// The effects of a tap on `kind`, rendered from the view at `revision`.
    func activate(_ kind: DetailActionKind, shownAt revision: UInt64) -> [DetailEffect] {
        step(.activate(revision: revision, action: kind)).effects
    }
}

/// Where the phone page places Rust's actions (Android `PhoneDetailActions`):
/// the primary start as the page's main control, Save and the watch toggle as
/// icons, retries as recoverable notices, and everything else (Start over,
/// Clear progress, Undo, the other watch direction) in the overflow menu.
/// Order within each place is Rust's; every action is placed exactly once.
struct DetailActionLayout: Hashable, Sendable {
    var primary: DetailAction?
    var save: DetailAction?
    var watchToggle: DetailAction?
    var retries: [DetailAction]
    var overflow: [DetailAction]

    static let empty = DetailActionLayout(actions: [])

    init(actions: [DetailAction]) {
        let primary = actions.first(where: { $0.group == .playback && $0.role == .primary })
        let save = actions.first(where: { $0.kind == .saveToCollection })
        let marks = actions.filter { $0.kind == .markWatched || $0.kind == .markUnwatched }
        let watchToggle = marks.first(where: { $0.availability == .enabled }) ?? marks.first
        let retries = actions.filter { $0.kind == .retryWatch || $0.kind == .retryWatchWrite }
        let placed = [primary, save, watchToggle].compactMap { $0?.kind } + retries.map(\.kind)
        self.primary = primary
        self.save = save
        self.watchToggle = watchToggle
        self.retries = retries
        self.overflow = actions.filter { !placed.contains($0.kind) }
    }

    /// Every placed action, for checks that nothing is dropped or doubled.
    var all: [DetailAction] {
        [primary, save, watchToggle].compactMap { $0 } + retries + overflow
    }
}

/// Actions as rendered, with the revision a tap on them must carry.
struct DetailShownActions: Hashable, Sendable {
    var revision: UInt64
    var layout: DetailActionLayout
    /// What each play subject named when these actions were rendered. The
    /// episode behind a Play is host-side, so it can change while Rust's
    /// revision does not; a tap plays what it showed.
    var targets = DetailPlayTargets()
    /// A refresh can replace the reviewed grant or revision without
    /// changing the enabled action labels Rust projected.
    var watchTarget: DetailWatchTarget? = nil

    static let none = DetailShownActions(revision: 0, layout: .empty)
}

extension DetailAction {
    var isEnabled: Bool { availability == .enabled }

    /// Why the action cannot be taken, in Rust copy.
    var disabledReason: String? {
        if case .disabled(let reason) = availability { return reason.en }
        return nil
    }

    /// The same action with another label (display only; taps carry `kind`).
    func relabeled(_ text: String) -> DetailAction {
        DetailAction(kind: kind, label: CopyText(key: label.key, en: text), role: role, group: group,
                     availability: availability, effect: effect)
    }
}
