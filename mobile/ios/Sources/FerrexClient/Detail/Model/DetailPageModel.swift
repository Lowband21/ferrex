import Foundation
import Observation
import FerrexPresentationCore
import FerrexPresentationFfi

struct DetailCatchUp {
    let shown: DetailShownActions
    let hint: String
    let blocker: String?
}

/// One detail page visit: reads the record and its watch state, projects them
/// through `DetailPagePlanner` into Rust's `DetailPageHandle`, and carries out
/// the effects Rust returns for taps (D10-D13, D17).
///
/// It holds no decision of its own: which actions exist, their order,
/// availability and copy, and whether a tap does anything are the handle's.
/// Taps carry the revision they were rendered at (`DetailShownActions`).
@MainActor
@Observable
final class DetailPageModel {
    enum Phase: Hashable, Sendable {
        case loading
        case ready
        /// Nothing could be read, not even from cache.
        case failed(message: String)
    }

    let item: ItemKey
    private(set) var phase: Phase = .loading
    private(set) var content: DetailContent?

    /// Follow is only offered for a current series. The command also
    /// verifies this provider ID against a fresh media reference.
    var followSeriesID: UInt64? {
        guard freshness == .fresh, case .series(let series, _, _) = record,
              series.id == item.media, let tmdb = series.tmdbID, tmdb > 0 else { return nil }
        return UInt64(tmdb)
    }
    /// The page's actions as rendered, with their revision.
    private(set) var actions = DetailShownActions.none
    /// Rust's recovery actions; taps carry `actions.revision` (one view).
    private(set) var recovery: [DetailAction] = []
    /// The selected season's menu, from its own controller.
    private(set) var seasonActions = DetailShownActions.none
    /// Content rails in Rust's section order, each with Rust's activation.
    private(set) var rails: [DetailRail] = []
    /// Rust's status note where the phone shows one: season progress that
    /// could not be read (D12).
    private(set) var status: String?
    /// Rust's item note for a movie or episode, else series or season counts.
    private(set) var watchSummary: DetailWatchSummary?
    /// Which source plays the title, as the server said it last.
    private(set) var playsFrom: PlaysFrom?
    /// The launch gate is open, so card Play buttons can start (D8).
    private(set) var canLaunch = true
    /// Why card Play buttons cannot start, in Rust's launch-gate copy.
    private(set) var launchBlocked: String?

    private let services: DetailServices
    private let page: DetailPageController
    private let season: DetailPageController
    /// The frame this page was opened on.
    private let caller: CallerToken
    @ObservationIgnored private var record: DetailRecord?
    @ObservationIgnored private var freshness = DetailFreshness.fresh
    @ObservationIgnored private var watch = DetailWatchSnapshot()
    @ObservationIgnored private var plan: DetailPlan?
    @ObservationIgnored private var selection: SeriesSelection?
    @ObservationIgnored private var generation = 0
    /// Watch writes, apart from record loads: a settled write always applies
    /// unless a newer write superseded it.
    @ObservationIgnored private var writeSequence = 0
    @ObservationIgnored private var writeInFlight = false

    init(item: ItemKey, services: DetailServices) {
        self.item = item
        self.services = services
        page = DetailPageController(clock: services.clock)
        season = DetailPageController(clock: services.clock)
        caller = services.navigator.caller
        selection = services.navigator.seriesSelection
    }

    // MARK: Loading

    /// Reads the record and shows it, then reads its watch state and which
    /// source plays it. A failed re-read keeps the shown record and marks it
    /// stale (DET-06).
    func load() async {
        generation += 1
        let current = generation
        if record == nil {
            phase = .loading
        }
        let result = await services.records.record(for: item)
        guard current == generation else { return }
        switch result {
        case .failed(let message):
            if record == nil {
                phase = .failed(message: message)
            } else {
                freshness = .failed(message: message)
                refresh()
            }
            return
        case .loaded(let loaded, let loadedFreshness):
            record = loaded
            freshness = loadedFreshness
        }
        refresh()
        phase = .ready
        if case .missing? = record { return }
        async let source: Void = readSource()
        await reloadWatch(current)
        await source
    }

    /// The server is back in the same session: reads again what an outage
    /// left unread. A page that has read everything stays as it is, with an
    /// open "Find my place" too.
    func restored() async {
        if freshness != .fresh || watch.availability != .ready {
            await load()
        } else if playsFrom == nil {
            await readSource()
        }
    }

    /// Asks which source plays the title. Without an answer the last one stays.
    func readSource() async {
        let current = generation
        guard let from = await services.records.playsFrom(item), current == generation else { return }
        playsFrom = from
    }

    private func reloadWatch(_ current: Int) async {
        guard let record else { return }
        // A read started before a command, or while it was pending, may
        // return the old revision after the command has already settled.
        let write = writeSequence
        let updating = writeInFlight
        let snapshot = await services.watch.snapshot(for: record)
        guard current == generation, write == writeSequence, updating == writeInFlight else { return }
        watch = snapshot
        // A write still running holds further writes (D11) until it settles.
        if writeInFlight { watch.pending = true }
        refresh()
    }

    /// Where the page's Back goes, for its label.
    var backLabel: String {
        services.navigator.backTitle.map { "Back to \($0)" } ?? "Back"
    }

    /// Projects the page again from what is known now, readiness included.
    func refresh() {
        guard let record else { return }
        let readiness = services.readiness.readiness
        let plan = DetailPagePlanner.plan(DetailPlanInput(
            item: item, record: record, freshness: freshness, watch: watch, readiness: readiness,
            recovery: services.recovery?.supported ?? [], canSave: services.saving?.canSave == true, selection: selection))
        self.plan = plan
        page.show(plan.facts)
        let view = page.view
        actions = DetailShownActions(revision: page.revision, layout: DetailActionLayout(
            actions: (view?.actions ?? []).map { Self.labeled($0, plan.targets) },
            scope: plan.content.kind == .series || plan.content.kind == .season ? .episodes : .title),
            targets: plan.targets, watchTarget: plan.watchTarget)
        recovery = view?.recovery ?? []
        status = Self.statusNote(view, plan.facts)
        watchSummary = view?.itemNote.map { Self.summary($0, plan.targets.item) } ?? plan.content.aggregateWatch
        rails = Self.ordered(plan.content.rails, view?.sections ?? [])
        if let selector = plan.content.seasons {
            season.show(selector.facts)
            let choices = (season.view?.actions ?? []).map { Self.labeled($0, selector.targets) }
            seasonActions = DetailShownActions(revision: season.revision,
                layout: .seasonMenu(choices, targets: selector.targets, series: actions),
                targets: selector.targets, watchTarget: selector.watchTarget)
        } else {
            seasonActions = .none
        }
        let gate = launchGate(readiness: readiness)
        canLaunch = gate == .open
        if case .blocked(_, let copy) = gate { launchBlocked = copy.en } else { launchBlocked = nil }
        content = plan.content
    }

    /// Story is an alternate presentation of the very same primary Play.
    /// A returning series may start at zero in the next regular episode.
    /// These facts only decide whether to offer the shortcut. They never
    /// authorize a single frame of a replay.
    var catchUp: DetailCatchUp? {
        guard freshness == .fresh, watch.availability == .ready, !watch.pending,
              let primary = actions.layout.primary, case .play(let subject, _, false) = primary.effect,
              let target = actions.targets[subject], DetailKey.canonical(target.subject.file.id) != nil else { return nil }
        let hint: String
        switch primary.kind {
        case .resume:
            guard item.kind == .movie || item.kind == .series || item.kind == .episode,
                  case .recorded(let row) = target.progress, row.positionMs >= 1_000, !row.pendingMutation else { return nil }
            hint = "Open Story at your resume point. The video starts paused."
        case .playNext, .play:
            guard let place = target.coordinates, place.season > 0, place.episode > 0,
                  let series = target.subject.series, let key = DetailKey.canonical(series) else { return nil }
            let previous: [DetailEpisode]
            let earlierSeason: Bool
            switch record {
            case .series(_, _, .available(let episodes)):
                previous = episodes
                earlierSeason = false
            case .episode(let episode, _, let siblings):
                guard DetailKey.canonical(episode.id) == target.subject.media else { return nil }
                previous = siblings
                earlierSeason = place.season > 1 && episode.hasEarlierSeasonForStory
            default: return nil
            }
            guard earlierSeason || previous.contains(where: { episode in
                guard episode.seasonNumber > 0, episode.episodeNumber > 0,
                      (episode.seasonNumber, episode.episodeNumber) < (place.season, place.episode),
                      DetailKey.canonical(episode.series) == key, let id = DetailKey.canonical(episode.id) else { return false }
                if item.kind == .episode {
                    // A deliberate episode choice can start a new profile.
                    // Only the later confirmation can include earlier scenes.
                    guard let file = episode.file, let fileID = DetailKey.canonical(file.id) else { return false }
                    return id != target.subject.media && fileID != target.subject.file.id
                }
                return DetailPagePlanner.episodeState(id, watch) != .unwatched
            }) else { return nil }
            hint = "Open Story before S\(place.season) E\(place.episode) starts."
        default: return nil
        }
        return DetailCatchUp(shown: actions, hint: hint, blocker: primary.disabledReason ?? services.playback.catchUpBlocker)
    }

    func canOfferStory(in shown: DetailShownActions) async -> Bool {
        guard catchUp?.shown == shown, let primary = shown.layout.primary,
              case .play(let subject, _, false) = primary.effect,
              let target = shown.targets[subject] else { return false }
        let available = await services.playback.storyAvailable(for: target.subject.file.id)
        return available && !Task.isCancelled && catchUp?.shown == shown
    }

    /// One capability read for both controls, including a series the
    /// current viewer has never played here.
    var storyActions: DetailShownActions? {
        guard freshness == .fresh, watch.availability == .ready, !watch.pending,
              item.kind == .movie || item.kind == .episode || item.kind == .series,
              let primary = actions.layout.primary, case .play(let subject, _, false) = primary.effect,
              let target = actions.targets[subject], DetailKey.canonical(target.subject.file.id) != nil else { return nil }
        if case .recorded(let row) = target.progress, row.pendingMutation { return nil }
        if primary.kind == .resume {
            guard case .recorded(let row) = target.progress, (1_000...604_800_000).contains(row.positionMs)
            else { return nil }
        }
        return actions
    }

    func detailStory(in shown: DetailShownActions) async -> DetailStoryAccess? {
        guard storyActions == shown, let primary = shown.layout.primary,
              case .play(let subject, _, false) = primary.effect, let target = shown.targets[subject] else { return nil }
        let access = await services.playback.detailStory(for: target.subject.file.id)
        guard !Task.isCancelled, storyActions == shown else { return nil }
        return access
    }

    var placeBlocker: String? {
        if let reason = actions.layout.primary?.disabledReason ?? launchBlocked { return reason }
        if services.playback.catchUpBlocker != nil { return "Close the current player or leave the party to find your place." }
        return nil
    }

    func findMyPlace(in shown: DetailShownActions, access: PlaceAccess) -> PlaceFinder? {
        guard placeBlocker == nil, storyActions == shown, let record,
              let primary = shown.layout.primary, primary.isEnabled, case .play(let subject, _, false) = primary.effect,
              let target = shown.targets[subject], access.source.tools == true,
              UUID(uuidString: target.subject.file.id) == access.source.file_id,
              (try? access.connection.requireCurrent()) != nil else { return nil }
        // A later episode can be marked watched while the next action
        // still points at the pilot. The badge alone can't establish a
        // ceiling for the episode tour.
        let returning = primary.kind == .resume || catchUp != nil
        guard let search = PlaceSearch(record: record, primary: primary, target: target, returning: returning)
        else { return nil }
        let visit = token
        guard services.navigator.caller == visit else { return nil }
        return PlaceFinder(search: search, shown: shown, access: access) { [weak self] in
            guard let self else { return false }
            return self.services.navigator.caller == visit && self.storyActions == shown &&
                self.canLaunch && self.placeBlocker == nil
        }
    }

    @discardableResult
    func playFromPlace(_ finder: PlaceFinder) -> Bool {
        let shown = finder.shown
        guard let selection = finder.confirmed, finder.current, storyActions == shown, let primary = shown.layout.primary,
              primary.isEnabled, page.activate(primary.kind, shownAt: shown.revision).contains(primary.effect) else {
            return false
        }
        let chosen = finder.search.entries[selection.entry].target
        let start: StartRequest = selection.position == 0 ? .fromBeginning : .at(seconds: Double(selection.position) / 1_000)
        services.playback.play(DetailPlayRequest(target: chosen.target, subject: chosen.subject, start: start,
                                                mpv: false, caller: token, title: chosen.title,
                                                originalPlace: finder.originalPlace, fromPlace: true))
        return true
    }

    func openStory(in shown: DetailShownActions) async {
        guard let current = catchUp, current.shown == shown, current.blocker == nil,
              let primary = shown.layout.primary, primary.isEnabled else { return }
        for effect in page.activate(primary.kind, shownAt: shown.revision) {
            guard case .play = effect, effect == primary.effect else { continue }
            await perform(effect, shown: shown, catchUp: true)
        }
    }

    // MARK: Taps

    /// A tap on one of the page's actions as they were rendered (`shown`):
    /// Rust drops it unless `shown.revision` is current, and Play plays the
    /// episode `shown` named.
    func activate(_ action: DetailAction, in shown: DetailShownActions) async {
        for effect in page.activate(action.kind, shownAt: shown.revision) {
            await perform(effect, shown: shown)
        }
    }

    /// A tap on one of the page's actions, rendered at `revision` with the targets shown now.
    func activate(_ action: DetailAction, shownAt revision: UInt64) async {
        var shown = actions
        shown.revision = revision
        await activate(action, in: shown)
    }

    /// A tap on one of the shown season's own controls as rendered (`shown`).
    func activateSeason(_ action: DetailAction, in shown: DetailShownActions) async {
        // Two seasons can project identical facts and share a Rust revision.
        guard shown == seasonActions, shown.layout.overflow.contains(action) else { return }
        for effect in season.activate(action.kind, shownAt: shown.revision) {
            await perform(effect, shown: shown)
        }
    }

    /// A tap on one of the shown season's own controls, rendered at `revision` with the targets shown now.
    func activateSeason(_ action: DetailAction, shownAt revision: UInt64) async {
        var shown = seasonActions
        shown.revision = revision
        await activateSeason(action, in: shown)
    }

    /// Retry on a notice: Rust's Retry cache (Retry details) action.
    func retryDetails() async {
        guard let retry = recovery.first(where: { $0.kind == .recovery(kind: .retryCache) }) else {
            await load()
            return
        }
        await activate(retry, shownAt: actions.revision)
    }

    /// A season chip on a series page: recorded on the series frame, so Back
    /// and restore keep it.
    func selectSeason(_ key: MediaKey) {
        guard item.kind == .series, selection?.season != key else { return }
        let next = SeriesSelection(season: key, episode: nil)
        selection = next
        services.navigator.navigateSeries(item, selection: next, action: .open, caller: token)
        refresh()
    }

    /// A rail card, when Rust's section activation opens details (D13).
    func open(_ card: DetailRailItem, in rail: DetailRail) {
        guard rail.activation == .openDetail else { return }
        switch card.destination {
        case .inert:
            return
        case .season(let key):
            selectSeason(key)
        case .episode(let link):
            if item.kind == .series, let series = link.series, let selected = link.selection {
                selection = selected
                services.navigator.navigateSeries(series, selection: selected, action: .open, caller: token)
            }
            services.navigator.open(.detail(item: link.item), caller: token, title: content?.title)
        case .sibling(let link):
            if let series = link.series, let selected = link.selection {
                services.navigator.navigateSeries(series, selection: selected, action: .sibling, caller: token)
            } else {
                services.navigator.open(.detail(item: link.item), caller: token, title: content?.title)
            }
        }
    }

    /// A card's own Play: the episode's saved position decides where it starts.
    func play(_ card: DetailRailItem) {
        guard canLaunch, let playable = card.play else { return }
        services.playback.play(DetailPlayRequest(target: playable.target, subject: playable.subject, start: .saved,
                                                 mpv: false, caller: token, title: playable.title))
    }

    /// An episode's or season's parent control (DET-08).
    func openParent(_ link: DetailParentLink) {
        services.navigator.navigateSeries(link.series, selection: link.selection, action: .parent, caller: token)
    }

    func back() {
        services.navigator.back()
    }

    // MARK: Effects

    private func perform(_ effect: DetailEffect, shown: DetailShownActions, catchUp: Bool = false) async {
        switch effect {
        case .play(let subject, let start, let mpv):
            guard let playable = shown.targets[subject] else { return }
            services.playback.play(DetailPlayRequest(target: playable.target, subject: playable.subject, start: start,
                                                     mpv: mpv, caller: token, title: playable.title, catchUp: catchUp))
        case .openSave:
            services.saving?.openSave(for: item, title: content?.title ?? "")
        case .watch(let command):
            await performWatch(command, on: shown.watchTarget)
        case .recover(let kind):
            await recover(kind)
        }
    }

    private func performWatch(_ command: WatchCommand, on target: DetailWatchTarget?) async {
        guard let record else { return }
        if command == .reload {
            await reloadWatch(generation)
            return
        }
        guard let target, target == plan?.watchTarget || target == plan?.content.seasons?.watchTarget else { return }
        writeSequence += 1
        let write = writeSequence
        writeInFlight = true
        // Rust shows "Updating…" and holds further writes while this runs (D11).
        watch.pending = true
        refresh()
        let snapshot = await services.watch.perform(command, on: target, for: record)
        // A page belongs to one item, so the settled state applies whatever
        // record loads ran meanwhile (a Retry during the write); only a newer
        // write supersedes it.
        guard write == writeSequence else { return }
        writeInFlight = false
        watch = snapshot
        refresh()
    }

    private func recover(_ kind: RecoveryKind) async {
        switch kind {
        case .back:
            services.navigator.back()
        case .retryCache:
            if services.recovery?.supported.contains(.retryCache) == true {
                services.recovery?.perform(.retryCache)
            }
            await load()
        default:
            services.recovery?.perform(kind)
        }
    }

    /// The navigator's token while this page's frame is on top (a season
    /// selection starts a new visit of the same frame), else the one captured
    /// when the page opened, which Rust drops as stale (I2).
    private var token: CallerToken {
        let live = services.navigator.caller
        return live.frame == caller.frame ? live : caller
    }

    // MARK: Projection helpers

    private static func labeled(_ action: DetailAction, _ targets: DetailPlayTargets) -> DetailAction {
        guard case .play(let subject, _, _) = action.effect else { return action }
        return labeled(action, targets[subject])
    }

    /// Starts of an episode name it (`episodePlayLabel`), as Android does;
    /// Start over, Play from beginning and Play in MPV keep Rust's copy.
    private static func labeled(_ action: DetailAction, _ playable: DetailPlayable?) -> DetailAction {
        guard let playable, let place = playable.coordinates else { return action }
        switch action.kind {
        case .resume:
            var position: UInt64?
            if case .recorded(let row) = playable.progress {
                position = row.positionMs
            }
            return action.relabeled(episodePlayLabel(resume: true, season: place.season, episode: place.episode,
                                                     positionMs: position))
        case .play, .playAgain, .playNext:
            return action.relabeled(episodePlayLabel(resume: false, season: place.season, episode: place.episode,
                                                     positionMs: nil))
        default:
            return action
        }
    }

    private static func statusNote(_ view: DetailPageView?, _ facts: DetailFacts) -> String? {
        guard case .episodes(_, _, _, _, _, let progress) = facts.playback, case .unavailable = progress else { return nil }
        return view?.status?.en
    }

    private static func summary(_ note: ItemNote, _ playable: DetailPlayable?) -> DetailWatchSummary {
        switch note.watch {
        case .completed: DetailWatchSummary(message: note.copy.en, progress: 1, tone: .success)
        case .inProgress: DetailWatchSummary(message: note.copy.en, progress: share(playable?.progress), tone: .accent)
        case .unwatched: DetailWatchSummary(message: note.copy.en, progress: nil, tone: .muted)
        }
    }

    private static func share(_ fact: ProgressFact?) -> Double? {
        guard case .recorded(let row)? = fact, let duration = row.durationMs, duration > 0 else { return nil }
        return min(Double(row.positionMs) / Double(duration), 1)
    }

    /// Rails in Rust's section order (D13), each with Rust's activation.
    private static func ordered(_ rails: [DetailRail], _ sections: [DetailSection]) -> [DetailRail] {
        sections.compactMap { section in
            guard var rail = rails.first(where: { $0.kind == section.kind }) else { return nil }
            rail.activation = section.activation
            return rail
        }
    }
}
