import Foundation
import Observation
import FerrexPresentationCore

/// Text search, pagination and explicit discovery runs. Edits are scoped to
/// the displayed revision and never replace a usable page on failure.
@MainActor
@Observable
public final class MediaSearchModel {
    public private(set) var state = MediaSearchState()
    /// Bumps when the query, tab or binding resets the results; the screen's
    /// debounced search task is keyed by it.
    public private(set) var pendingRevision: UInt64 = 0
    private(set) var bindingRevision: UInt64 = 0

    /// The libraries the bound account may see (canonical lowercase UUIDs);
    /// rows and cache misses outside them reject the page, as Android's
    /// `PhoneSearchController.rows()` does. Nil checks nothing (no scope known).
    @ObservationIgnored public var permittedLibraries: Set<String>?

    @ObservationIgnored private var authority: Authority?
    @ObservationIgnored private var owner: BrowseOwner?
    @ObservationIgnored private var generation: UInt64 = 0
    @ObservationIgnored private var normalBeforeDiscovery: MediaSearchState?
    @ObservationIgnored private var consumedCursors: Set<String> = []
    /// The source read in flight, cancelled when its answer can no longer be used.
    @ObservationIgnored private var readTask: Task<MediaSearchOutcome, Never>?
    private let service: any SearchService
    private let debounce: @MainActor () async -> Bool

    /// `debounce` waits before a typed query is sent and returns false when
    /// the wait was cancelled; tests pass one that returns at once.
    public init(service: any SearchService,
                debounce: @escaping @MainActor () async -> Bool = { (try? await Task.sleep(for: .milliseconds(350))) != nil }) {
        self.service = service
        self.debounce = debounce
    }

    public var supportsDiscovery: Bool { service.supportsDiscovery }

    func prepareDiscovery() async {
        guard authority != nil else { return }
        let binding = bindingRevision
        await service.prepareDiscovery()
        guard binding == bindingRevision, authority != nil, state.mode == .search else { return }
        state.canDiscover = trimmedQuery.count >= 2 && service.supportsDiscovery
    }

    // MARK: Binding

    /// Binds to `authority`. Another account or server clears the query; a new
    /// epoch of the same one keeps it and reads again.
    func bind(_ authority: Authority?) {
        guard authority != self.authority else { return }
        bindingRevision &+= 1
        self.authority = authority
        guard let authority else {
            // Not ready right now: the read in flight is cancelled; the query,
            // tab and results stay until the session is ready again.
            cancelReads()
            generation &+= 1
            state.generation = generation
            state.appending = false
            return
        }
        let next = BrowseOwner(authority)
        let sameAccount = owner == next
        owner = next
        reset(query: sameAccount ? state.query : "", tab: sameAccount ? state.tab : .movies)
    }

    /// The account signed out: its query and results go.
    func forget() {
        bindingRevision &+= 1
        authority = nil
        owner = nil
        permittedLibraries = nil
        reset(query: "", tab: .movies)
    }

    /// Adopts the shell envelope's search draft; call it after `bind`.
    func adopt(query: String, tabName: String) {
        reset(query: query, tab: MediaSearchTab(envelopeName: tabName) ?? state.tab)
    }

    private func cancelReads() {
        readTask?.cancel()
        readTask = nil
    }

    /// Runs one source read the model can cancel.
    private func read(_ work: Task<MediaSearchOutcome, Never>) async -> MediaSearchOutcome {
        readTask = work
        let result = await work.value
        if readTask == work { readTask = nil }
        return result
    }

    private func reset(query: String, tab: MediaSearchTab) {
        cancelReads()
        generation &+= 1
        consumedCursors = []
        normalBeforeDiscovery = nil
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        var next = MediaSearchState()
        next.identity = MediaSearchState.identity(query: query, tab: tab, mode: .search)
        next.generation = generation
        next.query = query
        next.tab = tab
        next.phase = authority == nil ? .unavailable : trimmed.count == 1 ? .keepTyping : .idle
        next.canDiscover = authority != nil && trimmed.count >= 2 && service.supportsDiscovery
        state = next
        pendingRevision &+= 1
    }

    // MARK: Editing

    /// The query field changed. Only a change beyond surrounding spaces resets the results.
    public func editQuery(_ text: String) {
        guard authority != nil else {
            state.query = text
            return
        }
        if text.trimmingCharacters(in: .whitespacesAndNewlines) == state.query.trimmingCharacters(in: .whitespacesAndNewlines) {
            state.query = text
        } else {
            reset(query: text, tab: state.tab)
        }
    }

    public func clear() {
        editQuery("")
    }

    /// Another tab: Search reads again; Discover shows the same run's results of that kind.
    public func selectTab(_ tab: MediaSearchTab) {
        guard tab != state.tab else { return }
        if state.mode == .discovery {
            state.tab = tab
            if let page = state.outcome?.page { state.entries = entries(for: page, tab: tab, mode: .discovery) ?? [] }
        } else {
            reset(query: state.query, tab: tab)
        }
    }

    /// Runs the search a reset left pending, after the debounce.
    public func runPendingSearch() async {
        guard authority != nil, state.mode == .search, state.phase == .idle, trimmedQuery.count >= 2 else { return }
        let token = generation
        guard await debounce(), generation == token, state.phase == .idle else { return }
        await startSearch()
    }

    // MARK: Actions

    public func retry() async {
        guard state.mode == .search, state.canRetry else { return }
        if state.appendError != nil {
            await append()
        } else {
            await startSearch()
        }
    }

    /// Runs the current search again (after Retry sync repaired cache misses),
    /// whether or not the page offers Retry.
    public func searchAgain() async {
        guard authority != nil, state.mode == .search, trimmedQuery.count >= 2 else { return }
        await startSearch()
    }

    public func loadMore() async {
        guard state.canLoadMore else { return }
        await append()
    }

    /// A row near the end came on screen: read the next page once; a failure
    /// waits for an explicit retry.
    public func rowAppeared(_ key: String) async {
        guard state.mode == .search, state.canLoadMore, state.appendError == nil,
              state.entries.suffix(4).contains(where: { $0.key == key }) else { return }
        await append()
    }

    /// Starts a Discover run. Only this explicit action starts one.
    public func discover() async {
        guard state.canDiscover, state.discoveryStatus != .running else { return }
        await startDiscovery()
    }

    public func rerunDiscovery() async {
        guard state.canRerunDiscovery else { return }
        await startDiscovery()
    }

    public func followUp(review: UUID, instruction: String) async {
        let text = instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        guard state.discoveryStatus == .complete, state.outcome?.page?.discovery?.reviewID == review,
              !text.isEmpty, text.utf8.count <= 512 else { return }
        await startDiscovery(change: (review, text))
    }

    /// Cancels a running Discover. The search results it replaced come back
    /// when they answer the same query and tab; otherwise Search starts over.
    public func cancelDiscovery() {
        guard state.mode == .discovery, state.discoveryStatus == .running else { return }
        // The server run stops too, not only its answer.
        cancelReads()
        generation &+= 1
        let current = state
        if current.outcome?.page?.discovery != nil {
            state.generation = generation
            state.phase = .ready
            state.discoveryStatus = .complete
            state.canCancelDiscovery = false
            state.canRerunDiscovery = true
            return
        }
        if let previous = normalBeforeDiscovery, previous.phase == .ready, previous.outcome != nil,
           previous.query.trimmingCharacters(in: .whitespacesAndNewlines) == trimmedQuery, previous.tab == current.tab {
            var restored = previous
            restored.generation = generation
            restored.discoveryStatus = .cancelled
            restored.appending = false
            restored.canLoadMore = previous.nextCursor != nil && previous.appendError == nil
            state = restored
        } else {
            reset(query: current.query, tab: current.tab)
        }
        normalBeforeDiscovery = nil
    }

    /// The tapped row's detail route, resolved against the rows on screen.
    public func route(forEntry key: String) -> BrowseDetailRoute? {
        guard case .resolved(let result) = state.entries.first(where: { $0.key == key })?.row else { return nil }
        return result.route
    }

    // MARK: Reads

    private var trimmedQuery: String { state.query.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func startSearch() async {
        guard let authority else { return }
        let query = trimmedQuery
        guard query.count >= 2 else { return }
        generation &+= 1
        consumedCursors = []
        let token = generation
        var next = state
        next.identity = MediaSearchState.identity(query: next.query, tab: next.tab, mode: .search)
        next.generation = token
        next.mode = .search
        next.phase = .loadingFirst
        next.outcome = nil
        next.entries = []
        next.appending = false
        next.appendError = nil
        next.nextCursor = nil
        next.discoveryStatus = .inactive
        next.canRetry = false
        next.canLoadMore = false
        next.canDiscover = service.supportsDiscovery
        next.canCancelDiscovery = false
        next.canRerunDiscovery = false
        state = next
        let service = self.service
        let request = MediaSearchRequest(text: query, tab: next.tab, cursor: nil)
        let result = await read(Task { await service.search(request) })
        guard accepts(next.identity, token, authority) else { return }
        acceptFirst(result, mode: .search)
    }

    private func append() async {
        guard let authority, let cursor = state.nextCursor, state.mode == .search, !state.appending,
              case .results(let previous) = state.outcome else { return }
        let identity = state.identity
        let token = generation
        let query = trimmedQuery
        let tab = state.tab
        state.appending = true
        state.appendError = nil
        state.canRetry = false
        state.canLoadMore = false
        let service = self.service
        let request = MediaSearchRequest(text: query, tab: tab, cursor: cursor)
        let result = await read(Task { await service.search(request) })
        guard accepts(identity, token, authority) else { return }
        let accepted = validated(result, query: query, mode: .search)
        var combined: MediaSearchPage?
        switch accepted {
        case .noResults:
            combined = MediaSearchPage(query: previous.query, rows: previous.rows, staleCache: previous.staleCache,
                                       nextCursor: nil, totalGroups: previous.totalGroups, discovery: previous.discovery)
        case .results(let page):
            let replayed = page.nextCursor.map { $0 == cursor || consumedCursors.contains($0) } ?? false
            if page.totalGroups == previous.totalGroups, !replayed {
                combined = MediaSearchPage(query: page.query, rows: previous.rows + page.rows,
                                           staleCache: previous.staleCache || page.staleCache, nextCursor: page.nextCursor,
                                           totalGroups: page.totalGroups, discovery: page.discovery)
            }
        case .failure:
            combined = nil
        }
        if let combined, let keyed = entries(for: combined, tab: tab, mode: .search) {
            consumedCursors.insert(cursor)
            state.outcome = .results(combined)
            state.entries = keyed
            state.nextCursor = combined.nextCursor
            state.appending = false
            state.appendError = nil
            state.canLoadMore = combined.nextCursor != nil
            state.canRetry = false
        } else {
            let failure = accepted.failure ?? self.failure("Search page changed. Retry the current page.")
            state.appending = false
            state.appendError = failure
            state.canRetry = failure.retryable
            state.canLoadMore = false
        }
    }

    private func startDiscovery(change: (id: UUID, instruction: String)? = nil) async {
        let previous = state
        guard let authority else { return }
        let query = trimmedQuery
        guard query.count >= 2 else { return }
        if state.mode == .search { normalBeforeDiscovery = state }
        generation &+= 1
        let token = generation
        var next = state
        next.identity = MediaSearchState.identity(query: next.query, tab: next.tab, mode: .discovery)
        next.generation = token
        next.mode = .discovery
        next.phase = .loadingFirst
        next.followUpError = nil
        if change == nil {
            next.outcome = nil
            next.entries = []
        }
        next.appending = false
        next.appendError = nil
        next.nextCursor = nil
        next.discoveryStatus = .running
        next.canRetry = false
        next.canLoadMore = false
        next.canDiscover = false
        next.canCancelDiscovery = true
        next.canRerunDiscovery = false
        state = next
        let service = self.service
        let result = await read(Task {
            if let change { return await service.followUp(query, review: change.id, instruction: change.instruction) }
            return await service.discover(query)
        })
        guard accepts(next.identity, token, authority) else { return }
        acceptFirst(result, mode: .discovery)
        if change != nil, let failure = state.outcome?.failure {
            state = previous
            state.generation = token
            state.followUpError = failure.message
        }
    }

    private func accepts(_ identity: String, _ token: UInt64, _ authority: Authority) -> Bool {
        self.authority == authority && state.identity == identity && state.generation == token && generation == token
    }

    private func acceptFirst(_ result: MediaSearchOutcome, mode: MediaSearchMode) {
        let accepted = validated(result, query: trimmedQuery, mode: mode)
        var keyed: [MediaSearchEntry]?
        if let page = accepted.page { keyed = entries(for: page, tab: state.tab, mode: mode) }
        let outcome: MediaSearchOutcome = accepted.page != nil && keyed == nil
            ? .failure(failure("Search returned duplicate or invalid occurrences.")) : accepted
        let failed = outcome.failure != nil
        state.phase = .ready
        state.outcome = outcome
        state.entries = failed ? [] : keyed ?? []
        state.nextCursor = outcome.page?.nextCursor
        state.appending = false
        state.appendError = nil
        state.discoveryStatus = mode == .discovery ? (failed ? .failed : .complete) : .inactive
        state.canRetry = mode == .search && outcome.failure?.retryable == true
        state.canLoadMore = mode == .search && outcome.page?.nextCursor != nil
        state.canDiscover = mode == .search && service.supportsDiscovery
        state.canCancelDiscovery = false
        state.canRerunDiscovery = mode == .discovery
    }

    private func validated(_ result: MediaSearchOutcome, query: String, mode: MediaSearchMode) -> MediaSearchOutcome {
        if result.query != query { return .failure(failure("Search response belongs to a different query.")) }
        if let page = result.page {
            if (page.nextCursor?.utf8.count ?? 0) > 8192 { return .failure(failure("Search cursor is invalid.")) }
            if mode == .discovery && page.nextCursor != nil {
                return .failure(failure("Discovery did not return a terminal result."))
            }
            if mode == .discovery && page.rows.contains(where: { $0.kind != .movie && $0.kind != .series }) {
                return .failure(failure("Discovery returned an unsupported result type."))
            }
        }
        return result
    }

    /// Keyed rows, or nil when the page is not usable: two rows are the same
    /// occurrence, a row would open something other than what it shows, or a
    /// row or cache miss names a library the account may not see (Android
    /// `PhoneSearchController.rows()`). Discover shows the selected tab's kind.
    private func entries(for page: MediaSearchPage, tab: MediaSearchTab, mode: MediaSearchMode) -> [MediaSearchEntry]? {
        var keys = Set<String>()
        var all: [MediaSearchEntry] = []
        for row in page.rows {
            let key = row.key
            guard keys.insert(key).inserted, admits(row) else { return nil }
            all.append(MediaSearchEntry(key: key, row: row))
        }
        return mode == .discovery ? all.filter { $0.row.kind == tab.kind } : all
    }

    private func admits(_ row: MediaSearchRow) -> Bool {
        switch row {
        case .resolved(let result):
            guard result.route.media == result.media, result.route.kind == result.kind else { return false }
            return permittedLibraries.map { $0.contains(result.route.library.value) } ?? true
        case .cacheMiss(let miss):
            guard let permitted = permittedLibraries else { return true }
            return miss.attemptedLibraries.allSatisfy { permitted.contains($0.value) }
        }
    }

    private func failure(_ message: String) -> MediaSearchFailure {
        MediaSearchFailure(query: trimmedQuery, kind: .invalidResponse, message: message, retryable: true)
    }
}
