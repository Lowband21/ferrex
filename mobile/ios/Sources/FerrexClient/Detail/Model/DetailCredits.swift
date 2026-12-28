import Foundation
import FerrexPresentationCore
import Observation

/// Remember navigation choices, never a previous read or its permissions.
struct DetailChoice {
    var person: Int64?
    var reveal: BrowseDetailRoute?
    var revision: UUID?
}

/// One visit of the title and one selection from its visible credits.
@MainActor
struct DetailCreditSource {
    struct Key: Equatable {
        let caller: CallerToken
        let session: FeatureSession
        let origin: MediaConnections.Node
        let person: Int64?
        let revision: UUID?
    }

    let entry: ConnectionEntry
    let frame: FrameId
    let item: ItemKey
    let key: Key
    let personName: String?
    let reveal: BrowseDetailRoute?

    init?(_ shell: PhoneShellModel?, _ store: BrowseStore?, item: ItemKey, rails: [DetailRail]) {
        guard let entry = ConnectionEntry(shell, store, route: .detail(item)),
              entry.permitsPoster(item), let origin = MediaConnections.Node.origin(entry.route) else { return nil }
        self.entry = entry
        self.item = item
        frame = entry.shell.view.top.id
        let choice = entry.features.detailChoices[entry.shell.view.top.id] ?? DetailChoice()
        let credit = choice.person.flatMap { id in
            rails.lazy.filter { $0.card == .profile }.flatMap(\.items).first { $0.personID == id }
        }
        personName = credit?.title
        key = Key(caller: entry.caller, session: entry.session, origin: origin, person: credit?.personID,
                  revision: choice.revision)
        reveal = choice.person == key.person ? choice.reveal : nil
    }

    var current: Bool {
        entry.current && entry.features.detailChoices[frame]?.revision == key.revision
    }

    func choose(_ person: Int64?) {
        guard current, entry.posterIsCurrent(item), person.map({ $0 > 0 }) ?? true else { return }
        entry.features.detailChoices.set(frame, DetailChoice(person: person, revision: UUID()))
    }

    func open(_ film: DetailMatches.Film, using target: ConnectionEntry) {
        guard current, target.posterIsCurrent(film.route.item),
              target.shell.open(.detail(item: film.route.item), caller: key.caller, title: film.title) else { return }
        entry.features.detailChoices.set(frame, DetailChoice(person: key.person, reveal: film.route, revision: key.revision))
    }

    func restored() {
        guard current, reveal != nil else { return }
        entry.features.detailChoices.set(frame, DetailChoice(person: key.person, revision: key.revision))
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
    let films: [Film]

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
            var seen = Set<BrowseID>()
            let picks = group.items.compactMap { card -> Film? in
                guard let link = card.open, link.mediaId != origin.work, let route = link.route,
                      !card.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                      seen.insert(route.media).inserted else { return nil }
                let timing = card.subtitle.hasPrefix("Film · ") ? String(card.subtitle.dropFirst(7)) : card.subtitle
                return Film(route: route, poster: link.poster, title: card.title, subtitle: timing,
                            credit: person == nil ? nil : card.detailRole(
                                for: page.title, hasSharedFacts: group.shared?.isEmpty == false))
            }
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
                films = visible
                return
            }
        }
        return nil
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
    private var result: Result = .loading

    func visible(_ source: DetailCreditSource) -> Result? {
        guard source.current else { return nil }
        let value = key == source.key ? result : .loading
        if case .matches = value { return value }
        // Only a deliberate portrait selection gets progress, retry or empty
        // copy. A server without discovery leaves ordinary Details intact.
        return source.key.person != nil ? value : nil
    }

    func read(_ source: DetailCreditSource?) async {
        guard !Task.isCancelled else { return }
        let ticket = UUID()
        request = ticket
        key = source?.key
        result = .loading
        guard let source, source.current else { return }
        let origin = source.key.origin
        let node = source.key.person.map { MediaConnections.Node(person: $0) } ?? origin
        do {
            if source.key.person == nil && source.reveal == nil {
                try await Task.sleep(for: .milliseconds(180))
            }
            guard !Task.isCancelled, request == ticket, source.current else { return }
            let page = try await source.entry.features.connections(.init(source: node), in: source.entry.session)
            guard !Task.isCancelled, request == ticket, source.current else { return }
            result = DetailMatches(page, for: origin, person: source.key.person).map(Result.matches) ?? .empty
        } catch {
            guard !Task.isCancelled, request == ticket, source.current else { return }
            result = .failed
        }
    }

    func poster(_ film: DetailMatches.Film, for source: DetailCreditSource) -> ConnectionEntry? {
        let ticket = request
        return source.entry.forSuggestion(film.route) { [weak self] in
            guard let self, self.request == ticket,
                  case let .matches(row) = self.visible(source) else { return false }
            return row.films.contains { $0.route == film.route }
        }
    }
}
