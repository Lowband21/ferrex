import Foundation
import FerrexPresentationCore
import Observation

/// Remember navigation choices, never a previous read or its permissions.
struct DetailChoice {
    var person: Int64?
    var reveal: BrowseDetailRoute?
    var related: DetailRelatedPosition?
    var revision: UUID?
    var section: SectionKind?
    var portrait: String?
    var grid: CreditGridPosition?
}

struct CreditGridPosition {
    let route: BrowseDetailRoute
    let page: Int
}

/// One visit of the title and one selection from its visible credits.
@MainActor
struct DetailCreditSource {
    struct Key: Equatable {
        let caller: CallerToken
        let visit: Int
        let session: FeatureSession
        let origin: MediaConnections.Node
        let person: Int64?
        let revision: UUID?
    }

    let entry: ConnectionEntry
    let frame: FrameId
    let item: ItemKey
    let key: Key
    let selectedCredit: DetailRailItem?
    var personName: String? { selectedCredit?.title }
    /// Keep a selected actor and their films together even when that person
    /// also appears in Crew. Never use a printed name to choose the row.
    let section: SectionKind?
    let selectedItem: String?
    let reveal: BrowseDetailRoute?
    let relatedReturn: DetailRelatedPosition?
    let gridReturn: CreditGridPosition?

    var titleKey: Key {
        Key(caller: key.caller, visit: key.visit, session: key.session, origin: key.origin,
            person: nil, revision: nil)
    }

    init?(_ shell: PhoneShellModel?, _ store: BrowseStore?, item: ItemKey, rails: [DetailRail]) {
        guard let entry = ConnectionEntry(shell, store, route: .detail(item)),
              entry.permitsPoster(item), let origin = MediaConnections.Node.origin(entry.route) else { return nil }
        self.entry = entry
        self.item = item
        frame = entry.shell.view.top.id
        let choice = entry.features.detailChoices[entry.shell.view.top.id] ?? DetailChoice()
        let profiles = rails.filter { $0.card == .profile && !$0.items.isEmpty }
        let chosen: DetailRail? = choice.person.flatMap { id in
            let candidates = profiles.filter { rail in rail.items.contains { $0.personID == id } }
            return candidates.first { $0.kind == choice.section } ?? candidates.first
        }
        // Guests can appear once per episode, even within the same rail.
        let appearances = chosen?.items.filter { $0.personID == choice.person }
        let credit = appearances?.first { $0.id == choice.portrait } ?? appearances?.first
        // A suggestion from the title stays near the watch controls. Only an
        // explicit selection joins its own portrait row.
        section = chosen?.kind
        selectedItem = credit?.id
        selectedCredit = credit
        key = Key(caller: entry.caller, visit: entry.shell.restores, session: entry.session,
                  origin: origin, person: credit?.personID, revision: choice.revision)
        reveal = choice.person == key.person ? choice.reveal : nil
        relatedReturn = choice.related
        gridReturn = credit != nil && credit?.personID == choice.person ? choice.grid : nil
    }

    // The caller token becomes current again on Back. The restoration
    // count distinguishes a fresh visit from a portrait change on this one.
    var titleCurrent: Bool {
        entry.current && key.visit == entry.shell.restores
    }

    var current: Bool {
        titleCurrent && entry.features.detailChoices[frame]?.revision == key.revision
    }

    func choose(_ person: Int64?, in rail: SectionKind? = nil, portrait: String? = nil) {
        guard current, entry.posterIsCurrent(item), person.map({ $0 > 0 }) ?? true else { return }
        let retry = person != nil && person == key.person && rail == nil
        let choice = DetailChoice(person: person, revision: UUID(),
                                  section: retry ? section : rail,
                                  portrait: retry ? selectedItem : portrait)
        entry.features.detailChoices.set(frame, choice)
    }

    func open(_ film: DetailMatches.Film, using target: ConnectionEntry, related: DetailRelatedPosition? = nil,
              grid: CreditGridPosition? = nil) {
        guard current, target.posterIsCurrent(film.route.item),
              target.shell.open(.detail(item: film.route.item), caller: key.caller, title: film.title) else { return }
        let choice = DetailChoice(person: key.person, reveal: related == nil ? film.route : nil,
                                  related: related, revision: key.revision,
                                  section: section, portrait: selectedItem, grid: grid)
        entry.features.detailChoices.set(frame, choice)
    }

    func follow(_ reason: MediaConnections.Action, for film: DetailMatches.Film, using target: ConnectionEntry,
                position: DetailRelatedPosition? = nil) {
        guard current, target.posterIsCurrent(film.route.item), reason.isTopic(of: key.origin) else { return }
        // The sheet can open a third title. Keep the original poster
        // available when Back eventually returns to this frame.
        if let position {
            let choice = DetailChoice(person: key.person, related: position, revision: key.revision,
                                      section: section, portrait: selectedItem)
            entry.features.detailChoices.set(frame, choice)
        }
        let path = MediaConnections.Trail(origin: key.origin, reason: reason.request)
        entry.features.connectionTrails.set(frame, path)
    }

    func restored() {
        guard current, reveal != nil || relatedReturn != nil else { return }
        let choice = DetailChoice(person: key.person, revision: key.revision,
                                  section: section, portrait: selectedItem)
        entry.features.detailChoices.set(frame, choice)
    }
}

extension MediaConnections.Card {
    /// Person pages provide the job as the label of an unscoped fact.
    /// A comparison or group fact cannot establish this title’s role.
    func detailRole(for person: String, hasSharedFacts: Bool) -> String? {
        for block in evidence ?? [] where block.scope.isEmpty {
            if let role = block.facts.first(where: { $0.value == person && !$0.label.isEmpty }) {
                return role.label
            }
        }
        return fallbackReasons(hasSharedFacts: hasSharedFacts).first
    }
}

/// One server-ranked group, using its own evidence and open links. Person
/// results can span several jobs, so the credit belongs under each title.
struct DetailMatches {
    struct Film: Identifiable {
        var id: BrowseDetailRoute { route }
        let route: BrowseDetailRoute
        let poster: BrowseImageKey?
        let title: String
        let subtitle: String
        var credit: String?
    }

    let lead: String
    let title: String
    let team: MediaConnections.Evidence?
    let films: [Film]
    let all: CreditBatch?

    static func titles(_ group: MediaConnections.Group, for origin: MediaConnections.Node,
                       person: Int64?, title: String) -> [Film] {
        var seen = Set<BrowseID>()
        return group.items.compactMap { card -> Film? in
            guard let link = card.open, link.mediaId != origin.work, let route = link.route,
                  !card.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  seen.insert(route.media).inserted else { return nil }
            let timing = card.subtitle.hasPrefix("Film · ") ? String(card.subtitle.dropFirst(7)) : card.subtitle
            return Film(route: route, poster: link.poster, title: card.title, subtitle: timing,
                        credit: person == nil ? nil : card.detailRole(
                            for: title, hasSharedFacts: group.shared?.isEmpty == false))
        }
    }

    init?(_ page: MediaConnections.Page, for origin: MediaConnections.Node, person: Int64?) {
        let groups = page.groups
        // Preserve the server's ordering within each kind of evidence.
        let ranked = person == nil
            ? groups.filter { $0.kind == "credits" && $0.detail == "Shared credit" }
                + groups.filter { $0.kind == "credits" && $0.detail != "Shared credit" }
                + groups.filter { $0.kind == "similarity" }
            : groups.filter { $0.kind == "credits" }
        for group in ranked {
            let heading: (String, String)
            if person != nil {
                heading = ("More credits for", page.title)
            } else if let known = ConnectionCopy.heading(group) {
                heading = known
            } else if group.kind == "credits" {
                heading = (group.detail == "Shared credit" ? "Shared credit" : "Shared credits", group.title)
            } else if group.detail == "A theme suggested by keywords or the synopsis" {
                heading = ("Possible theme", group.title)
            } else {
                heading = ("In common", group.title)
            }
            guard !heading.1.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            let picks = Self.titles(group, for: origin, person: person, title: page.title)
            if !picks.isEmpty {
                var visible = Array(picks.prefix(8))
                // Name a common role once. For mixed roles keep the precise
                // jobs on the individual titles.
                if person != nil, visible.allSatisfy({ $0.credit == "Cast" }) {
                    lead = "Also featuring"
                    for index in visible.indices { visible[index].credit = nil }
                } else {
                    lead = heading.0
                }
                title = heading.1
                team = person == nil && (group.primary?.facts.count ?? 0) > 1 ? group.primary : nil
                films = visible
                if let person {
                    let batch = CreditBatch(films: picks, actions: group.actions, person: person, page: 0)
                    all = picks.count > visible.count || batch.next != nil ? batch : nil
                } else {
                    all = nil
                }
                return
            }
        }
        return nil
    }
}

/// Store navigation anchors only. A fresh title read decides which posters
/// are still available on return, independently of the selected portrait.
struct DetailRelatedPosition {
    let target: BrowseDetailRoute
    let first: BrowseDetailRoute?
    var distance: Int = 0
    var viewport: CGSize = .zero
    var anchor: CGFloat = 0.14
}

struct DetailRelatedItem: Identifiable {
    let film: DetailMatches.Film
    let reason: MediaConnections.Action?
    var id: BrowseDetailRoute { film.route }

    static func row(_ page: MediaConnections.Page, origin: MediaConnections.Node,
                    excluding featured: DetailMatches?) -> [Self] {
        var seen = Set(featured?.films.map(\.route) ?? [])
        return (page.related ?? []).compactMap { item in
            guard item.open.mediaId != origin.work,
                  let route = item.open.route, route.kind == .movie || route.kind == .series,
                  !item.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  seen.insert(route).inserted else { return nil }
            let reason = item.reason
            if let reason, !reason.isTopic(of: origin) { return nil }
            let subtitle = item.subtitle.hasPrefix("Film · ") ? String(item.subtitle.dropFirst(7)) : item.subtitle
            let film = DetailMatches.Film(route: route, poster: item.open.poster,
                                          title: item.title, subtitle: subtitle)
            return Self(film: film, reason: reason)
        }
    }
}

extension MediaConnections.Action {
    func isTopic(of origin: MediaConnections.Node) -> Bool {
        request.source == origin && request.other == nil &&
            (request.view ?? "explore") == "explore" &&
            request.topic?.isEmpty == false &&
            !label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

@MainActor
@Observable
final class DetailCredits {
    enum Result {
        case loading
        case matches(DetailMatches)
        case empty
        case failed
    }

    private var key: DetailCreditSource.Key?
    private var request = UUID()
    private(set) var grid: DetailCreditListing?

    func showAll(_ source: DetailCreditSource) {
        guard source.current, source.entry.posterIsCurrent(source.item),
              let person = source.key.person, case let .matches(matches) = visible(source),
              let all = matches.all else { return }
        grid = DetailCreditListing(source: source, owner: self, person: person,
                                   title: matches.title, first: all)
    }

    func dismiss(_ listing: DetailCreditListing?) {
        if grid === listing { grid = nil }
    }

    private var result: Result = .loading
    private var person: MediaConnections.Profile?

    func profile(_ source: DetailCreditSource) -> MediaConnections.Profile? {
        guard key == source.key, source.current, person?.id == source.key.person else { return nil }
        return person
    }

    func visible(_ source: DetailCreditSource) -> Result? {
        guard source.current else { return nil }
        if source.key.person == nil {
            return titleKey == source.titleKey ? featured.map(Result.matches) : nil
        }
        return key == source.key ? result : .loading
    }

    // The title owns a single read across portrait changes. A later person
    // response must never change the lower row or the original suggestion.
    private var titleKey: DetailCreditSource.Key?
    private var titleRequest = UUID()
    private var featured: DetailMatches?
    private var titles: [DetailRelatedItem] = []

    func related(_ source: DetailCreditSource) -> [DetailRelatedItem] {
        source.current && titleKey == source.titleKey ? titles : []
    }

    func relatedPoster(_ item: DetailRelatedItem, for source: DetailCreditSource) -> ConnectionEntry? {
        let ticket = titleRequest
        return source.entry.forSuggestion(item.id) { [weak self] in
            guard let self, self.titleRequest == ticket else { return false }
            return self.related(source).contains { $0.id == item.id }
        }
    }

    func readTitle(_ source: DetailCreditSource?) async {
        guard !Task.isCancelled else { return }
        let ticket = UUID()
        titleRequest = ticket
        titleKey = source?.titleKey
        featured = nil
        titles = []
        guard let source, source.titleCurrent else { return }
        let origin = source.key.origin
        let includeRow = source.item.kind == .movie || source.item.kind == .series
        do {
            if source.reveal == nil && source.relatedReturn == nil {
                try await Task.sleep(for: .milliseconds(180))
            }
            guard !Task.isCancelled, titleRequest == ticket, source.titleCurrent else { return }
            let page = try await source.entry.features.connections(.init(source: origin), in: source.entry.session,
                                                                    related: includeRow)
            guard !Task.isCancelled, titleRequest == ticket, source.titleCurrent else { return }
            let automatic = DetailMatches(page, for: origin, person: nil)
            featured = automatic
            if includeRow {
                titles = DetailRelatedItem.row(page, origin: origin, excluding: automatic)
                if titles.isEmpty && source.relatedReturn != nil { source.restored() }
            }
        } catch {
            // Optional discovery must never block playback or show stale labels.
        }
    }

    func read(_ source: DetailCreditSource?) async {
        guard let source, let id = source.key.person else {
            await readTitle(source)
            return
        }
        guard !Task.isCancelled, source.current else { return }
        let ticket = UUID()
        request = ticket
        key = source.key
        grid = nil
        person = nil
        result = .loading
        do {
            let page = try await source.entry.features.connections(.init(source: .init(person: id)),
                                                                    in: source.entry.session)
            guard !Task.isCancelled, request == ticket, source.current else { return }
            person = page.profile
            result = DetailMatches(page, for: source.key.origin, person: id).map(Result.matches) ?? .empty
            if source.gridReturn != nil { showAll(source) }
        } catch {
            guard !Task.isCancelled, request == ticket, source.current else { return }
            result = .failed
        }
    }

    func poster(_ film: DetailMatches.Film, for source: DetailCreditSource) -> ConnectionEntry? {
        let ticket = source.key.person == nil ? titleRequest : request
        return source.entry.forSuggestion(film.route) { [weak self] in
            guard let self, (source.key.person == nil ? self.titleRequest : self.request) == ticket,
                  case let .matches(row) = self.visible(source) else { return false }
            return row.films.contains { $0.route == film.route }
        }
    }
}

/// The drawer and grid share the admitted first page. Only a server action
/// continuing this exact person's unfiltered credits can extend the grid.
struct CreditBatch {
    let films: [DetailMatches.Film]
    let next: Int?

    init(films: [DetailMatches.Film], actions: [MediaConnections.Action], person: Int64, page: Int) {
        self.films = films
        next = page < Int(UInt16.max) && actions.contains { action in
            let q = action.request
            let f = q.filters
            return q.source == .init(person: person) && q.other == nil && q.topic == nil
                && (q.view ?? "explore") == "explore" && q.page == page + 1
                && (q.text ?? "").isEmpty && (q.omit ?? []).isEmpty
                && f?.firstRole == nil && f?.secondRole == nil && f?.without == nil
                && f?.maxMinutes == nil && f?.hideWatched != true && f?.otherDirectors != true
                && f?.outsideGenres != true && f?.otherFranchises != true
        } ? page + 1 : nil
    }
}

@MainActor
@Observable
final class DetailCreditListing: Identifiable {
    nonisolated let id = UUID()
    let title: String
    let source: DetailCreditSource
    private let person: Int64
    private weak var owner: DetailCredits?
    private(set) var films: [DetailMatches.Film]
    private(set) var next: Int?
    private(set) var failed = false
    private(set) var reading = false
    private(set) var restoring: CreditGridPosition?
    private var pageByMedia: [BrowseID: Int]

    init(source: DetailCreditSource, owner: DetailCredits, person: Int64, title: String, first: CreditBatch) {
        self.owner = owner
        self.source = source
        self.person = person
        self.title = title
        films = first.films
        next = first.next
        pageByMedia = Dictionary(uniqueKeysWithValues: first.films.map { ($0.route.media, 0) })
        restoring = source.gridReturn
    }

    var current: Bool {
        owner?.grid === self && source.current && source.entry.posterIsCurrent(source.item)
    }

    func open(_ film: DetailMatches.Film) {
        guard current, let page = pageByMedia[film.route.media],
              let target = source.entry.forSuggestion(film.route, admitted: { [weak self] in
                  self?.current == true && self?.films.contains { $0.route == film.route } == true
              }) else { return }
        source.open(film, using: target, grid: CreditGridPosition(route: film.route, page: page))
    }

    // Navigation retains only the work ID and how far to re-read on Back.
    // A shorter or reordered library cannot cause an unbounded replay.
    func restore() async -> BrowseDetailRoute? {
        guard let position = restoring else { return nil }
        while current, !Task.isCancelled, let next, next <= position.page,
              pageByMedia[position.route.media] == nil {
            guard await more() else { return nil }
        }
        guard current, !Task.isCancelled else { return nil }
        restoring = nil
        return films.first { $0.route == position.route }?.route
    }

    @discardableResult
    func more() async -> Bool {
        guard current, !Task.isCancelled, let number = next, !reading else { return false }
        reading = true
        failed = false
        defer { reading = false }
        do {
            let query = MediaConnections.Query(source: .init(person: person), page: number)
            let reply = try await source.entry.features.connections(query, in: source.entry.session)
            guard current, !Task.isCancelled else { return false }
            guard let group = reply.groups.first(where: { $0.kind == "credits" }) else {
                next = nil
                return true
            }
            let picks = DetailMatches.titles(group, for: source.key.origin, person: person, title: reply.title)
            let batch = CreditBatch(films: picks, actions: group.actions, person: person, page: number)
            for film in batch.films where pageByMedia[film.route.media] == nil {
                pageByMedia[film.route.media] = number
                films.append(film)
            }
            next = batch.next
            return true
        } catch {
            if current && !Task.isCancelled { failed = true }
            return false
        }
    }
}
