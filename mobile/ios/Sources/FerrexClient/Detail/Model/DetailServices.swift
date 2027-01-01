import Observation
import FerrexFoundation
import FerrexPresentationCore

// The detail slice's dependencies, as protocols. Integration supplies them
// through `DetailEnvironment` (see DetailEnvironment.swift); tests use fakes.
// Each names the item that closes it.

/// Reads a page's record.
///
/// The client data layer conforms (`LiveDetailRecords`: library sync and
/// single-bundle hydration over the session's request seam); fakes and
/// fixtures do in tests and the development composition.
@MainActor
protocol DetailRecordSource: AnyObject {
    func record(for item: ItemKey) async -> DetailRecordLoad
    /// Which source plays a title. Nil when nobody said it, as with an older server.
    func playsFrom(_ item: ItemKey) async -> PlaysFrom?
}

extension DetailRecordSource {
    func playsFrom(_ item: ItemKey) async -> PlaysFrom? { nil }
}

/// Which watch record a command targets.
enum DetailWatchTarget: Hashable, Sendable {
    /// A movie or an episode.
    case media(MediaKey, kind: ItemKind)
    /// The exact grant and item revision a live page showed.
    case reviewed(DetailWatchReview)
    /// A season (bulk scope).
    case season(MediaKey, series: MediaKey)
    /// A series (bulk scope).
    case series(MediaKey)
}

/// Reads watch state and carries out watch commands.
///
/// Live item commands enter the owner's journal. `perform` returns after
/// the initial attempt. A delayed acknowledgement triggers a page refresh.
/// Bulk actions require a separate confirmed selection.
@MainActor
protocol DetailWatchSource: AnyObject {
    func snapshot(for record: DetailRecord) async -> DetailWatchSnapshot
    func perform(_ command: WatchCommand, on target: DetailWatchTarget, for record: DetailRecord) async -> DetailWatchSnapshot
}

/// A start the page hands to the player: the play-intent controller's own
/// inputs (`PlayTarget`, `StartRequest`), never a resolved position. The
/// player slice turns it into `PlayIntentEvent.activate(request:)` under the
/// current authority, and reports `NavEvent.playStarted(caller:)` with
/// `caller` once playback is admitted (D15).
struct DetailPlayRequest: Hashable, Sendable {
    var target: PlayTarget
    /// What `target` plays: the logical item and the file the player loads.
    var subject: DetailPlaybackSubject
    var start: StartRequest
    /// Play in MPV rather than the built-in player (never on iOS today).
    var mpv: Bool
    /// The detail frame Play was pressed on.
    var caller: CallerToken
    /// What plays, for the player's chrome.
    var title: String
    /// Open personal Story before the first Play, at the original start.
    var catchUp = false
    /// A reversible Find my place launch. Never a watch or enrollment write.
    var originalPlace: PlaceReturn? = nil
    /// Another file of the title, which the viewer has just agreed to.
    var source: String? = nil
    /// The start was found in the pictures of this very file. Another cut has something else there.
    var fromPlace = false
}

struct PlaceReturn: Hashable, Sendable {
    let target: DetailPlayable
    let revision: String
    let positionMS: UInt64

    var label: String {
        let prefix = target.coordinates.map { "S\($0.season) E\($0.episode) · " } ?? ""
        return prefix + StoryMoment.timestamp(positionMS)
    }
}

struct PlaceAccess {
    let source: StorySource
    let connection: StoryConnection
}

struct DetailStoryAccess {
    let catchUp: Bool
    let places: PlaceAccess?
}

/// Seam: the player slice (slice 10, `PlayIntentHandle`).
@MainActor
protocol DetailPlaybackRequesting: AnyObject {
    var catchUpBlocker: String? { get }
    func storyAvailable(for file: String) async -> Bool
    func detailStory(for file: String) async -> DetailStoryAccess?
    func play(_ request: DetailPlayRequest)
}

extension DetailPlaybackRequesting {
    var catchUpBlocker: String? { "Story isn’t available on this device." }
    func storyAvailable(for file: String) async -> Bool { false }
    func detailStory(for file: String) async -> DetailStoryAccess? {
        await storyAvailable(for: file) ? DetailStoryAccess(catchUp: true, places: nil) : nil
    }
}

/// The navigation a detail page asks for. Every call names the caller token
/// it was taken on; Rust drops late or stale ones (I2).
///
/// The shell implements it (`ShellDetailNavigator` in the composition):
/// `open`/`back` map onto `PhoneShellModel.open`/`back`, `navigateSeries` onto
/// `PhoneShellModel.seriesNavigate`, and `seriesSelection` reads
/// `seriesSelection(frame: view.top)`.
@MainActor
protocol DetailNavigating: AnyObject {
    /// The token for actions on the top frame now.
    var caller: CallerToken { get }
    /// The selected season and episode stored on the top frame, if any.
    var seriesSelection: SeriesSelection? { get }
    /// Where Back goes, for "Back to <title>" (Android's caller label); nil says "Back".
    var backTitle: String? { get }
    func open(_ surface: Surface, caller: CallerToken)
    /// Opens `surface` with the title the next frame's Back names.
    func open(_ surface: Surface, caller: CallerToken, title: String?)
    func navigateSeries(_ series: ItemKey, selection: SeriesSelection, action: SeriesNavigation, caller: CallerToken)
    func back()
}

extension DetailNavigating {
    var backTitle: String? { nil }

    func open(_ surface: Surface, caller: CallerToken, title: String?) {
        open(surface, caller: caller)
    }
}

/// Says that a visible page's record or watch state changed elsewhere
/// (playback ended, a library sync finished, a write from another surface),
/// so the page reads again. The data layer's sources bump `revision`;
/// conformers are `@Observable`.
@MainActor
protocol DetailChangeSignal: AnyObject, Observable {
    var revision: UInt64 { get }
}

/// Connection, cache and diagnostics recovery a detail page offers.
///
/// Seam: the Session and Settings slices (cache sync, change server, reset
/// connection, diagnostics export). `.back` and the page's own
/// reload are handled here; `supported` lists what the host can carry out.
@MainActor
protocol DetailRecoveryHandling: AnyObject {
    var supported: Set<RecoveryKind> { get }
    func perform(_ kind: RecoveryKind)
}

/// Opens collection save for a title.
///
/// Seam: the collections slice (`CollectionSaveHandle`).
@MainActor
protocol DetailSaving: AnyObject {
    var canSave: Bool { get }
    func openSave(for item: ItemKey, title: String)
}

extension DetailSaving {
    var canSave: Bool { true }
}

/// Launch-gate inputs (D8), read whenever the page is projected. An
/// `@Observable` provider makes a change re-project the visible page.
///
/// Seam: the Session slice, from `NativeSessionState`.
@MainActor
protocol DetailReadinessProviding: AnyObject {
    var readiness: Readiness { get }
}

/// Everything a detail page needs besides artwork.
@MainActor
final class DetailServices {
    let records: any DetailRecordSource
    let watch: any DetailWatchSource
    let playback: any DetailPlaybackRequesting
    let navigator: any DetailNavigating
    let readiness: any DetailReadinessProviding
    let recovery: (any DetailRecoveryHandling)?
    let saving: (any DetailSaving)?
    let clock: any PresentationClock
    /// Record and watch changes made elsewhere; nil when nothing reports them.
    let changes: (any DetailChangeSignal)?

    init(records: any DetailRecordSource, watch: any DetailWatchSource, playback: any DetailPlaybackRequesting,
         navigator: any DetailNavigating, readiness: any DetailReadinessProviding,
         recovery: (any DetailRecoveryHandling)? = nil, saving: (any DetailSaving)? = nil,
         clock: any PresentationClock, changes: (any DetailChangeSignal)? = nil) {
        self.records = records
        self.watch = watch
        self.playback = playback
        self.navigator = navigator
        self.readiness = readiness
        self.recovery = recovery
        self.saving = saving
        self.clock = clock
        self.changes = changes
    }
}
