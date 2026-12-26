import Foundation
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
import Observation

enum ChannelCreation: Hashable {
    case personal, reruns, manual, collection

    static func options(_ support: ChannelSupport, reruns: Bool = false) -> [Self] {
        var choices = [Self]()
        if support.personal { choices.append(.personal) }
        if support.personal && reruns { choices.append(.reruns) }
        choices.append(.manual)
        if support.collections { choices.append(.collection) }
        return choices
    }

    var label: String {
        switch self {
        case .personal: "Personal channel"
        case .reruns: "Favorite reruns"
        case .manual: "Build a lineup"
        case .collection: "Lineup from a collection"
        }
    }

    func explanation(collections: Bool) -> String {
        switch self {
        case .personal:
            collections ? "Take turns across series or collections. New episodes can join as you watch."
                        : "Take turns across series. New episodes can join as you watch."
        case .reruns: "Shuffle favorites one title at a time and repeat. Only this channel remembers your place."
        case .manual: "Pick titles or filter by genre, name and runtime. The lineup stops at the end."
        case .collection: "Start with an existing collection and review the play order."
        }
    }

    var symbol: String {
        switch self {
        case .personal: "repeat"
        case .reruns: "star"
        case .manual: "list.number"
        case .collection: "rectangle.stack"
        }
    }
}

enum ChannelEditorIntent {
    case new(ChannelCreation)
    case editing(ChannelSelection)
}

enum ChannelTurnLength: String, Hashable {
    case item = "One title"
    case episodes = "Episode count"
    case duration = "Approximate time"
}

struct ChannelPick: Identifiable {
    let id = UUID()
    let content: ContentId
    var route: BrowseDetailRoute?
    var title: String?
}

/// An editable source is identified by its slot, even when two turns draw
/// from the same series. No server mutation occurs until review is accepted.
@MainActor
@Observable
final class ChannelEditorModel {
    let kind: ChannelCreation
    let replacing: ChannelCard?
    private let originalSource: ChannelSavedSourceHandle?
    private(set) var replacingSource = false
    var savedSource: ChannelSavedSourceHandle? { replacingSource ? nil : originalSource }
    let options: ChannelEditorOptions
    let support: ChannelSupport
    let retained: Set<String>
    var title = ""
    var items = [ChannelPick]()
    var useFilters = false
    var filterLibraries = [String]()
    var genre = ""
    var matchingTitle = ""
    var maximumMinutes = ""
    var libraries = [LibraryInfo]()
    private var loadedLibraries = false
    var collectionID = ""
    var sources = [ScheduleSource]()
    struct EpisodeChange: Identifiable {
        let title: String
        let edit: ChannelEpisodeEdit
        var id: String { edit.key }
    }

    // A series can be in several collections or turns. Keep the label
    // from the authorized review so an obsolete edit can be undone on its
    // own even after that series stops appearing in the next preview.
    private(set) var episodeEdits = [String: EpisodeChange]()

    func setEpisodeEdit(_ edit: ChannelEpisodeEdit?, for choice: ChannelSeriesChoice) {
        guard personal, choice.editable, let series = choice.series, !uncertain, !discarded, savedID == nil else { return }
        if let edit {
            guard edit.key == choice.key, edit.series == series, edit.revision == choice.revision else { return }
            episodeEdits[choice.key] = EpisodeChange(title: choice.title ?? "Series", edit: edit)
        } else {
            episodeEdits.removeValue(forKey: choice.key)
        }
    }

    func undoEpisodeEdits(for key: String?) {
        guard !uncertain, !discarded, savedID == nil else { return }
        if let key { episodeEdits.removeValue(forKey: key) }
        else { episodeEdits.removeAll() }
    }

    var personal: Bool { kind == .personal || kind == .reruns }
    var names = [String: String]()
    var shuffle = true
    var turn: ChannelTurnLength = .item
    var count = 2
    var minutes = "30"
    var seconds = ""
    var limit: Int
    var savedID: String?
    var discarded = false
    var uncertain = false
    var collections = [CollectionHeader]()
    var collectionsFailed = false

    init(intent: ChannelEditorIntent, client: ChannelClientHandle) {
        let opts = client.editorOptions()
        let caps = client.support()
        options = opts
        support = caps
        limit = Int(caps.maxEntries)
        switch intent {
        case .new(let kind):
            self.kind = kind
            replacing = nil
            originalSource = nil
            retained = []
            if kind == .reruns { title = kind.label }
            shuffle = opts.shuffled
            turn = opts.oneItem ? .item : (opts.episodeCount ? .episodes : .duration)
            count = max(1, min(2, Int(opts.maxTurnItems)))
        case .editing(let selected):
            let detail = selected.detail
            replacing = detail.card
            originalSource = selected.savedSource
            title = detail.card.title
            if let saved = detail.schedule {
                kind = .personal
                retained = Set(saved.sources.filter { $0.progress != .ordinary }.map(\.sourceId))
                sources = saved.sources
                shuffle = saved.shuffle
                if let episodes = saved.episodes {
                    turn = .episodes
                    count = Int(episodes)
                } else if let duration = saved.timeMs {
                    turn = .duration
                    minutes = String(duration / 60_000)
                    let ms = duration % 60_000
                    seconds = ms == 0 ? "" : (ms % 1_000 == 0 ? String(ms / 1_000) : String(format: "%llu.%03llu", ms / 1_000, ms % 1_000))
                }
            } else {
                retained = []
                kind = detail.lineup?.collection == nil ? .manual : .collection
                if let filter = detail.lineup?.filter {
                    useFilters = true
                    filterLibraries = filter.libraries
                    genre = filter.genre
                    matchingTitle = filter.title
                    maximumMinutes = filter.minutes.map { String($0) } ?? ""
                }
                collectionID = detail.lineup?.collection ?? ""
                limit = Int(selected.savedSource?.limit() ?? detail.lineup?.limit ?? caps.maxEntries)
                items = detail.lineup?.items.map { ChannelPick(content: $0) } ?? []
            }
        }
    }

    /// Retain the negotiated source handle even while drafting a new
    /// selection. Reconstructing it from expanded episodes loses the rules.
    @discardableResult
    func setSourceReplacement(_ replace: Bool) -> Bool {
        guard let originalSource, replacing != nil, kind == .manual, !uncertain, !discarded,
              savedID == nil, replace != replacingSource else { return false }
        items.removeAll()
        useFilters = false
        filterLibraries.removeAll()
        libraries.removeAll()
        loadedLibraries = false
        genre = ""
        matchingTitle = ""
        maximumMinutes = ""
        limit = Int(originalSource.limit())
        replacingSource = replace
        return true
    }

    var turnOptions: [ChannelTurnLength] {
        var available = [ChannelTurnLength]()
        if options.oneItem { available.append(.item) }
        if options.episodeCount { available.append(.episodes) }
        if options.approximateTime { available.append(.duration) }
        return available
    }

    var trimmed: String { title.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// Preserve millisecond precision across edits, including an untouched
    /// duration that was created on another device.
    var durationMS: UInt64? {
        let parts = seconds.replacingOccurrences(of: ",", with: ".").split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count <= 2, let whole = UInt64(minutes.isEmpty ? "0" : minutes),
              whole <= (UInt64(Int64.max) - 60_000) / 60_000,
              let secs = UInt64(parts.first?.isEmpty == false ? String(parts[0]) : "0"), secs < 60 else { return nil }
        let digits = parts.count == 2 ? String(parts[1]) : ""
        guard digits.count <= 3, let fraction = UInt64((digits + "000").prefix(3)) else { return nil }
        let value = whole * 60_000 + secs * 1_000 + fraction
        return value > 0 ? value : nil
    }

    private var runtime: String { maximumMinutes.trimmingCharacters(in: .whitespacesAndNewlines) }

    var filter: ChannelLineupFilter? {
        guard useFilters, (1...50).contains(filterLibraries.count),
              filterLibraries.allSatisfy({ id in libraries.contains(where: { $0.id == id }) }),
              runtime.isEmpty || (Int64(runtime) ?? 0) > 0 else { return nil }
        return ChannelLineupFilter(libraries: filterLibraries, genre: genre, title: matchingTitle, minutes: Int64(runtime))
    }

    func selectLibrary(_ id: String, include: Bool) {
        if include {
            if !filterLibraries.contains(id), filterLibraries.count < 50,
               libraries.contains(where: { $0.id == id }) { filterLibraries.append(id) }
        } else {
            filterLibraries.removeAll { $0 == id }
        }
    }

    var issue: String? {
        if trimmed.isEmpty { return "Name this channel to continue." }
        if trimmed.utf8.count > 200 { return "Choose a shorter name." }
        if savedSource != nil { return nil }
        switch kind {
        case .personal, .reruns:
            if replacing == nil && sources.isEmpty { return support.collections ? "Add a series or collection." : "Add a series." }
            if sources.count > Int(options.maxSources) { return "Remove a source to fit the server’s limit." }
            if sources.contains(where: { $0.progress == .retain && !retained.contains($0.sourceId) }) {
                return "Choose where to start each new source with independent watch history."
            }
            if !turnOptions.contains(turn) { return "Choose an available turn length." }
            if turn == .duration && durationMS == nil { return "Enter a positive time with seconds below 60." }
            if turn == .episodes && !(1...max(1, Int(options.maxTurnItems))).contains(count) { return "Check the episode count." }
        case .manual:
            if useFilters {
                if filterLibraries.isEmpty { return "Choose a library for your lineup." }
                if !runtime.isEmpty && (Int64(runtime) ?? 0) < 1 { return "Enter whole minutes greater than zero." }
                if filter == nil { return "Check the selected libraries." }
                return nil
            }
            if items.isEmpty { return "Add at least one title." }
            if items.contains(where: { $0.route == nil }) { return "Resolve or remove unavailable titles before review." }
        case .collection:
            if !collections.contains(where: { $0.id == collectionID }) { return "Choose a collection." }
        }
        return nil
    }

    func addSource(series: Bool, id: String, title: String) {
        guard personal, sources.count < Int(options.maxSources) else { return }
        let slot = UUID().uuidString.lowercased()
        let rotation: ScheduleRotation = options.rotations.contains(.turn) ? .turn : (options.rotations.first ?? .turn)
        sources.append(ScheduleSource(sourceId: slot, kind: series ? .series : .collection, target: id,
                                      rotation: rotation, progress: kind == .reruns ? .retain : .ordinary,
                                      repeatWhenCaughtUp: kind == .reruns))
        names[slot] = title
    }

    func toggle(_ route: BrowseDetailRoute, title: String) {
        guard savedSource == nil, let content = try? ContentId(route.item) else { return }
        if let index = items.firstIndex(where: { $0.content == content }) {
            items.remove(at: index)
        } else if items.count < 50 {
            items.append(ChannelPick(content: content, route: route, title: title))
        }
    }

    func load(_ features: LiveFeatureData, in session: FeatureSession) async {
        guard savedSource == nil, let data = try? features.current(session) else { return }
        if kind == .manual {
            await data.librariesListed()
            guard features.session == session, !Task.isCancelled else { return }
            let state = data.repository.state
            if state.scope == session.scope && !state.libraryAccessRefused {
                libraries = state.libraries.filter { $0.kind != .unknown && session.scope.permits($0.id) }
                if !loadedLibraries, libraries.count == 1, let only = libraries.first, filterLibraries.isEmpty {
                    filterLibraries = [only.id]
                }
                loadedLibraries = !libraries.isEmpty
            } else {
                libraries = []
            }
        }
        if support.collections && kind != .manual {
            do {
                let headers = try await features.directory(in: session)
                try data.requireCurrent(session)
                collections = headers.filter { $0.visibility != nil }
                collectionsFailed = false
                for source in sources where source.kind == .collection {
                    names[source.sourceId] = collections.first { $0.id == source.target }?.title
                }
            } catch { collectionsFailed = true }
        }
        let savedItems = items.map(\.content)
        let series = sources.filter { $0.kind == .series }.map { ContentId(kind: .series, mediaId: $0.target) }
        guard !savedItems.isEmpty || !series.isEmpty,
              let routes = try? await data.resolve(savedItems + series, in: session), features.session == session else { return }
        for i in items.indices where items[i].route == nil {
            items[i].route = routes[items[i].content]?.detailRoute
        }
        // Name only items still in this draft after each read returns.
        let records = LiveDetailRecords(data: data)
        for content in savedItems + series {
            guard !Task.isCancelled, features.session == session else { return }
            guard let route = routes[content]?.detailRoute else { continue }
            let result = await records.record(for: route.item)
            guard !Task.isCancelled, features.session == session else { return }
            guard case .loaded(let record, _) = result else { continue }
            let label: String
            switch record {
            case .movie(let movie): label = movie.title
            case .series(let series, _, _): label = series.title
            case .episode(let episode, let parent, _):
                label = [parent?.title, "S\(episode.seasonNumber) E\(episode.episodeNumber)", episode.title].compactMap { $0 }.joined(separator: " · ")
            default: continue
            }
            for i in items.indices where items[i].content == content { items[i].title = label }
            for source in sources where source.kind == .series && source.target == content.mediaId { names[source.sourceId] = label }
        }
    }

    func preview(_ features: LiveFeatureData, from directory: ChannelDirectory) async throws -> ChannelConfirmation {
        guard issue == nil, !uncertain, savedID == nil else { throw ChannelDeliveryError.refused }
        if let savedSource {
            guard let replacing else { throw ChannelDeliveryError.changed }
            return try await features.previewChannel(title: trimmed, saved: savedSource, from: directory, replacing: replacing)
        }
        switch kind {
        case .personal, .reruns:
            let schedule = ChannelSchedule(shuffle: shuffle, episodes: turn == .episodes ? UInt16(count) : nil,
                                           timeMs: turn == .duration ? durationMS : nil, sources: sources)
            return try await features.previewChannel(title: trimmed, schedule: schedule, from: directory, replacing: replacing,
                                                     edits: episodeEdits.values.map(\.edit).sorted { $0.key < $1.key })
        case .manual:
            if useFilters {
                guard let filter else { throw ChannelDeliveryError.refused }
                return try await features.previewChannel(title: trimmed, filter: filter, from: directory,
                                                         replacing: replacing, limit: UInt16(limit))
            }
            let keys = items.compactMap { $0.route?.item }
            guard keys.count == items.count else { throw ChannelDeliveryError.changed }
            return try await features.previewChannel(title: trimmed, items: keys, from: directory,
                                                     replacing: replacing, limit: UInt16(limit))
        case .collection:
            guard let header = collections.first(where: { $0.id == collectionID }) else { throw ChannelDeliveryError.changed }
            return try await features.previewChannel(title: trimmed, collection: header, from: directory,
                                                     replacing: replacing, limit: UInt16(limit))
        }
    }
}
