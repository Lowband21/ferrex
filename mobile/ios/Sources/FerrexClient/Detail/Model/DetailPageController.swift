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

/// A page's actions where Rust's watch bar puts them on a phone
/// (`watchBar`, as on Android): the primary start as the main control, Save and
/// the watch toggle as icons, retries as recoverable notices, and everything
/// else behind the overflow menu. Every action is placed exactly once.
struct DetailActionLayout: Hashable, Sendable {
    var primary: DetailAction?
    var save: DetailAction?
    var watchToggle: DetailAction?
    var retries: [DetailAction]
    var overflow: [DetailAction]

    static let empty = DetailActionLayout(primary: nil, save: nil, watchToggle: nil, retries: [], overflow: [])

    private init(primary: DetailAction?, save: DetailAction?, watchToggle: DetailAction?, retries: [DetailAction],
                 overflow: [DetailAction]) {
        self.primary = primary
        self.save = save
        self.watchToggle = watchToggle
        self.retries = retries
        self.overflow = overflow
    }

    init(actions: [DetailAction], scope: BarScope = .title) {
        let bar = watchBar(controls: actions.map { .action(kind: $0.kind, enabled: $0.isEnabled) }, scope: scope, room: .compact)
        func action(_ slot: BarSlot) -> DetailAction { actions[Int(slot.index)] }
        self.init(primary: bar.primary.map(action),
                  save: bar.inline.first(where: { $0.place == .save }).map(action),
                  watchToggle: bar.inline.first(where: { $0.place == .toggle }).map(action),
                  retries: bar.retries.map(action), overflow: bar.more.map(action))
    }

    /// Keep Rust's list order. A retry or the exact same enabled start only needs one place.
    static func seasonMenu(_ actions: [DetailAction], targets: DetailPlayTargets, series: DetailShownActions) -> Self {
        let bar = watchBar(controls: actions.map { .action(kind: $0.kind, enabled: $0.isEnabled) }, scope: .episodes, room: .compact)
        func action(_ slot: BarSlot) -> DetailAction { actions[Int(slot.index)] }
        let choices = (watchBarList(bar: bar) + bar.retries).map(action).filter { choice in
            if choice.role == .retry { return !series.layout.retries.contains { $0.kind == choice.kind } }
            guard choice.role == .primary, choice.isEnabled, let start = series.layout.primary, start.isEnabled,
                  case .play(let subject, let position, _) = choice.effect,
                  case .play(let seriesSubject, let seriesPosition, _) = start.effect, position == seriesPosition,
                  let episode = targets[subject] else { return true }
            return episode.subject != series.targets[seriesSubject]?.subject
        }
        return Self(primary: nil, save: nil, watchToggle: nil, retries: [], overflow: choices)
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
