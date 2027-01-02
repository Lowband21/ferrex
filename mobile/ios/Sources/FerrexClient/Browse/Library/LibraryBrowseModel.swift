import Foundation
import Observation
import FerrexPresentationCore

/// Whether the library list can be shown.
public enum LibraryBrowsePhase: Hashable, Sendable {
    /// No authority is bound: nothing may be read.
    case unbound
    /// The first library read is in flight.
    case loading
    case ready
    /// The library list could not be read and none is cached.
    case failed(String)
}

/// The sort and filter staging state of the selected library (Android
/// `LibraryBrowseControlsState`): the applied query, the draft being edited,
/// and what the server advertised.
public struct LibraryBrowseControlsState: Hashable {
    public var library: BrowseLibrary?
    public var selection = LibraryBrowseSelection()
    public var capabilities: LibraryIndexCapabilities?
    /// The query of the read in flight.
    public var requestedQuery: LibraryBrowseQuery?
    public var loading = false
    public var error: String?
    public var draftError: String?
    public var inputErrors: [BrowseInputError] = []

    public init() {}

    public var draft: LibraryBrowseQuery { selection.draft }
    public var applied: LibraryBrowseQuery { selection.applied }
    public var inputs: LibraryBrowseDraftInputs { selection.inputs ?? LibraryBrowseDraftInputs(draft) }
    public var genreChoices: [BrowseGenre] { BrowseGenre.choices(for: library?.kind) }
    public var draftDiffers: Bool { draft != applied || draftError != nil }

    public var allowedSortFields: [BrowseSortField] {
        guard let kind = library?.kind else { return [] }
        return (capabilities?.availableSortFields ?? []).filter { $0.visible(for: kind) }
    }

    public var allowedFilterFields: [BrowseFilterField] {
        (capabilities?.availableFilterFields ?? []).filter { $0 != .mediaType }
    }

    /// Why a sort this library's kind could offer is not offered, or nil when it is.
    public func unavailableReason(_ field: BrowseSortField) -> String? {
        guard let kind = library?.kind, field.visible(for: kind), !allowedSortFields.contains(field) else { return nil }
        return capabilities == nil ? "Browse capabilities are not yet verified" : "This server does not advertise this sort"
    }

    /// Why a filter is not offered, or nil when it is.
    public func unavailableReason(_ field: BrowseFilterField) -> String? {
        guard field != .mediaType, !allowedFilterFields.contains(field) else { return nil }
        return capabilities == nil ? "Browse capabilities are not yet verified" : "This server does not advertise this filter"
    }

    public var canApply: Bool {
        !loading && draftError == nil && draftDiffers && capabilities?.supports(draft) == true
    }
}

/// The Libraries destination's owner (Android's Browse query owner and
/// `LibraryBrowseControls`): the permitted libraries, the selected library per
/// kind, each library's retained selection and layout, and the admitted
/// server order. Answers that arrive after the binding, the library or the
/// request changed are dropped.
@MainActor
@Observable
public final class LibraryBrowseModel {
    public private(set) var phase: LibraryBrowsePhase = .unbound
    public private(set) var libraries: [BrowseLibrary] = []
    public private(set) var status = LibraryCacheStatus(freshness: .empty)
    /// Why the last library read failed, while a cached list is still shown.
    public private(set) var listError: String?
    /// The kind of the library on screen.
    public private(set) var tab: BrowseLibraryKind = .movies
    public private(set) var selectedLibraryIDs: [BrowseLibraryKind: BrowseID] = [:]
    public private(set) var controls = LibraryBrowseControlsState()
    /// The last admitted order for the selected library.
    public private(set) var page: LibraryQueryPage?
    /// The layout for libraries without their own choice.
    public private(set) var defaultLayout: BrowseLayout = .posters
    public private(set) var layouts: [BrowseID: BrowseLayout] = [:]

    @ObservationIgnored private var selections: [BrowseID: LibraryBrowseSelection] = [:]
    @ObservationIgnored private var kinds: [BrowseID: BrowseLibraryKind] = [:]
    /// Library ids with retained state, least recently used first.
    @ObservationIgnored private var recency: [BrowseID] = []
    @ObservationIgnored private var authority: Authority?
    @ObservationIgnored private var owner: BrowseOwner?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var loaded = false
    private let catalog: any LibraryCatalog
    let viewports: BrowseViewportRetention

    /// The shell envelope's `MAX_LIBRARIES`.
    static let retainedLibraries = 16

    public init(catalog: any LibraryCatalog, viewports: BrowseViewportRetention) {
        self.catalog = catalog
        self.viewports = viewports
    }

    // MARK: Derived state

    public var selectedLibrary: BrowseLibrary? { controls.library }

    public var layout: BrowseLayout {
        controls.library.flatMap { layouts[$0.id] } ?? defaultLayout
    }

    /// The admitted order for the applied query, never one for a draft or a read in flight.
    public var currentPage: LibraryQueryPage? {
        guard !controls.loading, let page, page.query == controls.applied else { return nil }
        return page
    }

    /// The header's count (Android `PhoneBrowseQueryPresentation.countLabel`).
    public var countLabel: String {
        if controls.loading { return "Updating…" }
        if controls.error != nil { return "Unavailable" }
        guard let counts = currentPage?.counts else { return "Not ready" }
        return counts.matched == counts.total ? "\(counts.total) titles" : "\(counts.matched) of \(counts.total)"
    }

    /// The applied query in one line (Android `PhoneBrowseAppliedSummary`).
    public var appliedSummary: String {
        if controls.loading { return "Updating Browse…" }
        if controls.error != nil { return "Browse unavailable" }
        guard let counts = currentPage?.counts else { return "Browse results not ready" }
        let applied = controls.applied
        var text = "\(counts.matched) of \(counts.total) · \(applied.sort.label) · "
            + "\(applied.sort.directionLabel(applied.direction)) \(applied.direction.arrow)"
        let filters = applied.activeFilterCount
        if filters > 0 { text += " · \(filters) \(filters == 1 ? "filter" : "filters")" }
        return text
    }

    /// The same summary for VoiceOver, without symbols.
    public var accessibleSummary: String {
        let applied = controls.applied
        let filters = applied.activeFilterCount
        guard let counts = currentPage?.counts else { return appliedSummary }
        return "\(counts.matched) of \(counts.total) titles, \(applied.sort.label), "
            + "\(applied.sort.directionLabel(applied.direction)), \(filters) filter groups"
    }

    /// The retained-viewport key of what is on screen: library, applied query and layout.
    public var viewportKey: String? {
        guard let library = controls.library else { return nil }
        return "library:\(library.kind.label):\(library.id.value):\(layout.label):query:\(controls.applied.identityKey)"
    }

    /// The tapped card's detail route, resolved against the admitted order at tap time.
    public func route(forCard key: String) -> BrowseDetailRoute? {
        currentPage?.cards.first { $0.key == key }?.route
    }

    // MARK: Binding and loading

    /// Binds to `authority`. Another account or server starts over; a new
    /// epoch of the same one keeps each library's retained selection.
    func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        if let library = controls.library { selections[library.id] = controls.selection }
        self.authority = authority
        generation &+= 1
        loaded = false
        guard let authority else {
            // Not ready right now: answers in flight drop; what is on screen,
            // and everything retained, stays until the session is ready again.
            if controls.loading { controls.loading = false }
            controls.requestedQuery = nil
            return
        }
        page = nil
        controls = LibraryBrowseControlsState()
        let next = BrowseOwner(authority)
        if owner != next {
            owner = next
            forgetRetained()
        }
        phase = libraries.isEmpty ? .loading : .ready
    }

    /// The account signed out: nothing of it stays.
    func forget() {
        authority = nil
        owner = nil
        generation &+= 1
        loaded = false
        page = nil
        controls = LibraryBrowseControlsState()
        forgetRetained()
        phase = .unbound
    }

    private func forgetRetained() {
        libraries = []
        selections = [:]
        kinds = [:]
        recency = []
        layouts = [:]
        selectedLibraryIDs = [:]
        tab = .movies
        defaultLayout = .posters
        status = LibraryCacheStatus(freshness: .empty)
        listError = nil
    }

    /// Reads the libraries once per binding.
    public func loadIfNeeded() async {
        guard authority != nil, !loaded else { return }
        await load()
    }

    /// Reads the permitted libraries, keeps each kind's selection when it is
    /// still permitted (otherwise the first library of that kind), and reads
    /// the selected library's applied order.
    public func load() async {
        guard let authority else { return }
        generation &+= 1
        let token = generation
        loaded = true
        if libraries.isEmpty { phase = .loading }
        let snapshot = await catalog.libraries()
        guard current(authority, token) else { return }
        var seen = Set<BrowseID>()
        libraries = snapshot.libraries.filter { seen.insert($0.id).inserted }
        status = snapshot.status
        listError = snapshot.error
        if libraries.isEmpty, let error = snapshot.error {
            phase = .failed(error)
            // Nothing is listed: no removed library's name, count or controls stay.
            controls = LibraryBrowseControlsState()
            page = nil
            return
        }
        phase = .ready
        for kind in BrowseLibraryKind.allCases {
            let permitted = libraries.filter { $0.kind == kind }
            if let id = selectedLibraryIDs[kind], permitted.contains(where: { $0.id == id }) { continue }
            selectedLibraryIDs[kind] = permitted.first?.id
        }
        if selectedLibraryIDs[tab] == nil,
           let other = BrowseLibraryKind.allCases.first(where: { selectedLibraryIDs[$0] != nil }) {
            tab = other
        }
        guard let id = selectedLibraryIDs[tab], let library = libraries.first(where: { $0.id == id }) else {
            controls = LibraryBrowseControlsState()
            page = nil
            return
        }
        await open(library)
    }

    /// Chooses a permitted library; its kind becomes the tab.
    public func selectLibrary(_ library: BrowseLibrary) async {
        guard authority != nil, libraries.contains(library) else { return }
        guard library != controls.library else { return }
        tab = library.kind
        selectedLibraryIDs[library.kind] = library.id
        await open(library)
    }

    private func open(_ library: BrowseLibrary) async {
        if let previous = controls.library { selections[previous.id] = controls.selection }
        remember(library)
        var next = LibraryBrowseControlsState()
        next.library = library
        if let stored = selections[library.id]?.canonical() {
            next.selection = stored
            if let inputs = stored.inputs {
                let parsed = inputs.parse(over: stored.draft)
                if let query = parsed.query { next.selection.draft = query }
                next.draftError = parsed.errors.first?.message
                next.inputErrors = parsed.errors
            }
        }
        controls = next
        page = nil
        await request(controls.applied)
    }

    // MARK: Draft editing

    /// Edits one text field; only a complete parse replaces the typed draft.
    public func editInput(_ field: BrowseInputField, _ value: String) {
        changeInputs { $0.editing(field, value) }
    }

    public func selectWatch(_ choice: BrowseWatchChoice) {
        changeInputs { inputs in
            var next = inputs
            next.watch = choice
            return next
        }
    }

    private func changeInputs(_ update: (LibraryBrowseDraftInputs) -> LibraryBrowseDraftInputs) {
        guard controls.library != nil else { return }
        let inputs = update(controls.inputs)
        let parsed = inputs.parse(over: controls.draft)
        controls.selection.draft = parsed.query ?? controls.draft
        controls.selection.inputs = inputs
        controls.draftError = parsed.errors.first?.message
        controls.inputErrors = parsed.errors
        retain()
    }

    /// Stages a sort; incomplete text keeps blocking Apply.
    public func stageSort(_ field: BrowseSortField, _ direction: BrowseSortDirection) {
        guard controls.library != nil, controls.allowedSortFields.contains(field) else { return }
        controls.selection.draft.sort = field
        controls.selection.draft.direction = direction
        retain()
    }

    /// Another field starts at its default direction; the same field keeps its direction.
    public func selectSortField(_ field: BrowseSortField) {
        let draft = controls.draft
        stageSort(field, field == draft.sort ? draft.direction : field.defaultDirection)
    }

    public func toggleContentRating(_ label: String) {
        guard controls.library != nil, LibraryBrowseQuery.parentalRatingChoices.contains(label) else { return }
        var draft = controls.draft
        if !draft.contentRatings.insert(label).inserted { draft.contentRatings.remove(label) }
        controls.selection.draft = draft
        retain()
    }

    public func toggleGenre(_ genre: BrowseGenre) {
        guard controls.library != nil, controls.genreChoices.contains(genre) else { return }
        var draft = controls.draft
        if draft.genres.contains(genre.queryName) {
            draft.genres.remove(genre.queryName)
        } else {
            draft.genres.insert(genre.queryName)
        }
        guard let canonical = draft.canonical() else {
            controls.draftError = "Browse genre bounds are invalid"
            return
        }
        controls.selection.draft = canonical
        retain()
    }

    /// Clears every filter of the draft; the sort stays.
    public func clearFilters() {
        guard controls.library != nil else { return }
        var cleared = controls.draft
        cleared.genres = []
        cleared.contentRatings = []
        cleared.yearRange = nil
        cleared.ratingRange = nil
        cleared.resolutionRange = nil
        cleared.watchStatus = nil
        cleared.search = nil
        guard let canonical = cleared.canonical() else { return }
        controls.selection.draft = canonical
        controls.selection.inputs = nil
        controls.draftError = nil
        controls.inputErrors = []
        retain()
    }

    /// Asks the server for the draft. A draft with incomplete text is never sent.
    public func apply() async {
        guard controls.library != nil, controls.draftError == nil else { return }
        await request(controls.draft)
    }

    /// Drops the draft. A read in flight is abandoned; with no admitted order
    /// left for the applied query, it is read once more.
    public func cancelDraft() async {
        guard controls.library != nil else { return }
        let abandoned = controls.loading
        if abandoned { generation &+= 1 }
        let usable = abandoned ? nil : page.flatMap { $0.query == controls.applied ? $0 : nil }
        controls.selection.draft = controls.applied
        controls.selection.inputs = nil
        controls.requestedQuery = nil
        controls.loading = false
        controls.error = nil
        controls.draftError = nil
        controls.inputErrors = []
        page = usable
        retain()
        if usable == nil { await request(controls.applied) }
    }

    /// Reads the applied order again.
    public func retryQuery() async {
        await request(controls.applied)
    }

    /// Retries the library sync, then reads the libraries and the order again.
    public func retrySync() async {
        guard authority != nil else { return }
        await catalog.retrySync(controls.library)
        await load()
    }

    /// The server is back in the same session: reads again what it left
    /// unanswered. A page that loaded stays as it is.
    func restored() async {
        if case .failed = phase {
            await retrySync()
        } else if controls.error != nil {
            await retryQuery()
        }
    }

    /// Chooses the layout; a first visit to it carries the viewport's item, not its offset.
    public func setLayout(_ layout: BrowseLayout) {
        let source = viewportKey
        defaultLayout = layout
        if let library = controls.library { layouts[library.id] = layout }
        if let source, let destination = viewportKey, source != destination {
            viewports.carryIdentity(from: source, to: destination)
        }
    }

    private func request(_ query: LibraryBrowseQuery) async {
        guard let authority, let library = controls.library, libraries.contains(library) else { return }
        generation &+= 1
        let token = generation
        controls.requestedQuery = query
        controls.loading = true
        controls.error = nil
        page = nil
        let response = await catalog.query(query, in: library)
        guard current(authority, token), controls.library == library else { return }
        controls.loading = false
        controls.requestedQuery = nil
        if let capabilities = response.capabilities { controls.capabilities = capabilities }
        if let status = response.status { self.status = status }
        switch response.outcome {
        case .success(let answered):
            guard let applied = answered.query.canonical(), applied == query.canonical() else {
                controls.error = "Browse request was superseded"
                return
            }
            guard Set(answered.cards.map(\.key)).count == answered.cards.count else {
                controls.error = "Browse returned duplicate items. Retry the selected library."
                return
            }
            controls.selection.applied = applied
            page = LibraryQueryPage(query: applied, counts: answered.counts, cards: answered.cards)
            page?.groupIndex = answered.groupIndex
        case .unsupported(let message), .failure(let message):
            controls.error = message
        case .preparing:
            controls.error = "Ferrex is preparing this library. Retry the selected library."
        case .incomplete:
            controls.error = "Library index is incomplete"
        }
        retain()
    }

    private func current(_ authority: Authority, _ token: UInt64) -> Bool {
        self.authority == authority && generation == token
    }

    private func retain() {
        guard let library = controls.library else { return }
        selections[library.id] = controls.selection
        remember(library)
    }

    private func remember(_ library: BrowseLibrary) {
        kinds[library.id] = library.kind
        recency.removeAll { $0 == library.id }
        recency.append(library.id)
        while recency.count > Self.retainedLibraries {
            let dropped = recency.removeFirst()
            selections.removeValue(forKey: dropped)
            kinds.removeValue(forKey: dropped)
        }
    }

    // MARK: Shell envelope

    /// Each retained library's selection and layout, oldest first.
    func shellLibraryViews() -> [ShellLibraryView] {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return recency.compactMap { id in
            guard let kind = kinds[id] else { return nil }
            let selection = id == controls.library?.id ? controls.selection : (selections[id] ?? LibraryBrowseSelection())
            let browse = (try? encoder.encode(selection)).flatMap { data in
                data.count <= BrowseViewportRetention.maxKeyBytes ? String(data: data, encoding: .utf8) : nil
            }
            let applied = selection.applied
            return ShellLibraryView(libraryId: id.value, tab: kind.shellTab,
                                    sort: "\(applied.sort.rawValue).\(applied.direction.rawValue)",
                                    filter: applied.activeFilterCount == 0 ? "all" : "query",
                                    layout: layouts[id]?.shellLayout, browse: browse)
        }
    }

    /// Adopts a decoded envelope's Browse fields, after `bind`. A library whose
    /// stored selection does not decode is dropped, never guessed. What is on
    /// screen is replaced: a read in flight is abandoned and the next load
    /// opens the adopted selection.
    func adopt(tab: ShellTab, movieLibraryID: String?, seriesLibraryID: String?, layout: ShellLayout,
               views: [ShellLibraryView]) {
        generation &+= 1
        controls = LibraryBrowseControlsState()
        page = nil
        self.tab = BrowseLibraryKind(tab)
        selectedLibraryIDs[.movies] = movieLibraryID.flatMap { BrowseID($0) }
        selectedLibraryIDs[.series] = seriesLibraryID.flatMap { BrowseID($0) }
        defaultLayout = BrowseLayout(layout)
        let decoder = JSONDecoder()
        for view in views {
            guard let id = BrowseID(view.libraryId) else { continue }
            var selection: LibraryBrowseSelection?
            if let browse = view.browse {
                guard let decoded = try? decoder.decode(LibraryBrowseSelection.self, from: Data(browse.utf8)),
                      let canonical = decoded.canonical() else { continue }
                selection = canonical
            }
            kinds[id] = BrowseLibraryKind(view.tab)
            if let selection { selections[id] = selection }
            if let layout = view.layout { layouts[id] = BrowseLayout(layout) }
            recency.removeAll { $0 == id }
            recency.append(id)
        }
        while recency.count > Self.retainedLibraries {
            let dropped = recency.removeFirst()
            selections.removeValue(forKey: dropped)
            kinds.removeValue(forKey: dropped)
        }
        loaded = false
    }
}
