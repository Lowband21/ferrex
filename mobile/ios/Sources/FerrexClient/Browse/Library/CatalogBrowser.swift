import Foundation
import Observation
import struct FerrexRemoteCoreFfi.PartyTarget
import struct FerrexRemoteCoreFfi.PartyProgramme
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// Owned by one library view and one verified ready interval. No private
/// route, poster, lease or account name is written to the shell envelope.
@MainActor @Observable
final class CatalogBrowser {
    enum Command {
        case refresh, back, next, previous, scan, inspect, check
        case folders(String), create(String, [String]), people(String), share(CatalogRecipient)
        case browse(String, String), adding(String?)
        case go(CatalogRoute), playTitle(CatalogTitle), play(replay: Bool, position: UInt64? = nil)
        case room(MusicRoom, RoomAction, MusicRoom? = nil)
        case editViewer(Bool, UInt8, Int32, String?)
        case resumeQueue, moveQueue
        case sleep(UInt32?)
        case queuePage(UInt32?), playNext(UInt64)
        case skipThemes(Bool)
        case order(String), chooseOrder(String), episodeTitles, step(Step), shuffle, repeatMode, undoQueue, remove(UInt64), earlier(UInt64, UInt64)
    }

    enum Step {
        case previous, next, ended, choose(UInt64), switchCut(String, UInt64, CatalogLyricSelection?)
    }

    enum NoticeKind { case confirmation, warning, failedAction }

    struct Screen {
        var visit: CatalogVisit
        var controls: CatalogControls?
        var libraries = [CatalogFolder]()
        var page: CatalogPage?
        var detail: CatalogDetail?
        var parent = ""
        var query = ""
        var preset: String?
        var shelf = "library"
        var search = ""
        var sources = [CatalogSource]()
        var people = [CatalogRecipient]()
        var playback: CatalogPlayer?
        var order: CatalogWindow?
        var busy = false
        var earlier = false
        var more = false
        var notice: String?
        var noticeKind: NoticeKind = .failedAction

        func reread(_ visit: CatalogVisit) -> Self {
            var result = Self(visit: visit, controls: controls, libraries: libraries)
            result.shelf = shelf
            result.search = search
            if self.visit.route == visit.route {
                result.preset = preset
                result.page = page
                result.detail = detail
                result.parent = parent
                result.query = query
                result.people = people
                result.sources = sources
                result.earlier = earlier
                result.more = more
            }
            return result
        }
    }

    typealias Viewing = @MainActor (BrowseDetailRoute, String?, String, @MainActor () -> Bool) async -> Bool
    private let connection: CatalogConnection
    var downloads: DeviceDownloads? { connection.data.downloads }
    func downloadPlaylist(_ list: CatalogPlaylist) {
        guard current, list.library == selected?.id else { return }
        downloads?.start(connection, title: nil, kbps: audioKbps, album: false, playlist: list)
    }

    func download(_ detail: CatalogDetail) {
        guard current, screen.detail?.summary.target == detail.summary.target else { return }
        downloads?.start(connection, title: detail.summary, kbps: audioKbps, album: detail.orderings.contains("album"))
    }

    typealias SeriesPlayer = @MainActor (BrowseDetailRoute, String, Bool, @MainActor () -> Bool) async -> Bool
    @ObservationIgnored var seriesPlayer: SeriesPlayer?
    private let viewing: Viewing
    private let dismiss: @MainActor () -> Void
    private let permitted: @MainActor () -> Bool
    private let navigation: CatalogNavigationHandle
    @ObservationIgnored private var lineup = CatalogLineupHandle()
    @ObservationIgnored weak var listeningStore: BrowseStore?
    var audioKbps: UInt16?
    var leveling = 0

    private func trim(_ tags: CatalogNotes?) -> Float {
        guard let tags, !tags.video, selected?.family == "music" else { return 1 }
        switch leveling {
        case 1: return Float(tags.trackLevel) / Float(UInt16.max)
        case 2: return Float(tags.albumLevel) / Float(UInt16.max)
        default: return 1
        }
    }
    @ObservationIgnored private var output = false
    @ObservationIgnored private var expectedVideo: PartyTarget?
    @ObservationIgnored private var expectedProgramme: PartyProgramme?
    @ObservationIgnored private var stillJoining: (@MainActor () -> Bool)?
    @ObservationIgnored private var directory: CatalogSessionHandle?
    @ObservationIgnored private var pages = [CatalogRequestHandle]()
    @ObservationIgnored private var next: CatalogRequestHandle?
    @ObservationIgnored private var closed = false
    @ObservationIgnored private var managing = false
    private(set) var screen: Screen

    init(connection: CatalogConnection, permitted: @escaping @MainActor () -> Bool,
         viewing: @escaping Viewing, dismiss: @escaping @MainActor () -> Void) {
        self.connection = connection
        self.permitted = permitted
        self.viewing = viewing
        self.dismiss = dismiss
        let nav = CatalogNavigationHandle()
        self.navigation = nav
        self.screen = Screen(visit: nav.visit())
    }

    var current: Bool {
        !closed && permitted() && connection.data.featureSession == connection.session
            && connection.data.repository.bound == connection.session.scope
    }

    func belongs(to source: LiveFeatureData) -> Bool {
        current && source.data === connection.data && source.session == connection.session
    }

    var personalLibraries: [CatalogFolder] {
        guard current, screen.controls != nil else { return [] }
        return screen.libraries.filter { $0.enabled && $0.isPrivate && $0.family == "personal_videos" }
    }

    var browseLibraries: [CatalogFolder] {
        guard current else { return [] }
        return personalLibraries + screen.libraries.filter {
            $0.enabled && !$0.isPrivate && ["music", "mixed_video"].contains($0.family)
        }
    }

    var shelves: [String] {
        switch selected?.family {
        case "music": ["library", "albums", "artists", "songs", "genres", "folders", "videos", "favorites", "resume", "recent", "top", "rated", "unplayed",
            "composers", "works", "conductors", "performers", "labels", "years", "codecs"]
        case "mixed_video": ["library", "series", "franchises", "films", "episodes", "resume", "favorites", "recent", "unplayed", "rated",
            "genres", "studios", "premieres", "formats", "staff", "cast", "years", "languages", "subtitles"]
        default: []
        }
    }

    // Indexed Series retain their one picker row and ordinary video identity.
    func animeProfile(_ id: String?) -> CatalogFolder? {
        guard current, let id, screen.controls?.animeProfiles.contains(id) == true else { return nil }
        return screen.libraries.first { $0.id == id && $0.enabled && !$0.isPrivate && ["movies", "tvshows"].contains($0.family) }
    }

    var selected: CatalogFolder? {
        let id: String
        switch screen.visit.route {
        case .titles(let library), .children(let library, _, _), .detail(let library, _), .playing(let library, _), .sharing(let library):
            id = library
        default: return nil
        }
        return browseLibraries.first { $0.id == id } ?? animeProfile(id)
    }

    var canCreate: Bool { current && connection.session.fullAccess && screen.controls?.create == true }

    func canAdd(_ preset: String?) -> Bool {
        guard let preset else { return canCreate }
        return current && connection.session.fullAccess && screen.controls?.presets.contains(preset) == true
    }

    var managed: [CatalogFolder] {
        guard connection.session.fullAccess, let controls = screen.controls else { return [] }
        return personalLibraries.filter { controls.owned.contains($0.id) }
    }

    /// Switching the common picker invalidates every old request, even a
    /// pending detail or scan. Keep only the already verified directory.
    func deselect() {
        guard current, screen.playback == nil else { return }
        pages.removeAll()
        lineup = CatalogLineupHandle()
        managing = false
        next = nil
        screen = Screen(visit: navigation.reset(), controls: screen.controls, libraries: screen.libraries)
    }

    /// Settings can scan or edit grants without fetching a single title.
    func manage(_ folder: CatalogFolder) -> Bool {
        guard managed.contains(folder), screen.playback == nil else { return false }
        deselect()
        guard let visit = navigation.push(from: screen.visit.serial, route: .titles(library: folder.id)) else {
            return false
        }
        managing = true
        screen = screen.reread(visit)
        return true
    }

    func select(_ folder: CatalogFolder) async {
        guard browseLibraries.contains(folder) || animeProfile(folder.id) == folder, screen.playback == nil else { return }
        deselect()
        await act(.go(.titles(library: folder.id)), shown: screen.visit)
    }

    func show(_ title: CatalogTitle, from shown: CatalogVisit, play: Bool = false) async {
        guard valid(shown), screen.page?.titles.contains(title) == true,
              selected?.id == title.target.library else { return }
        lineup = CatalogLineupHandle()
        if !shelves.isEmpty, let titles = screen.page?.titles,
           let index = titles.firstIndex(of: title), lineup.insert(titles: titles, next: false) {
            _ = lineup.choose(number: UInt64(index + 1))
        }
        let route = CatalogRoute.detail(library: title.target.library, item: title.target.item)
        await act(play ? .playTitle(title) : .go(route), shown: shown)
    }

    private func valid(_ visit: CatalogVisit) -> Bool {
        current && navigation.visit() == visit && !Task.isCancelled
    }

    /// Save a timing correction without navigating or stopping the queue.
    func saveTiming(_ offset: Int32, visit: CatalogVisit, player: CatalogPlayer) async -> Bool {
        guard let directory, let detail = screen.detail, let viewer = detail.media?.viewer,
              detail.summary.kind == "music.recording", detail.media?.lyrics != nil,
              (-30_000...30_000).contains(offset), valid(visit), screen.playback === player else { return false }
        let target = detail.summary.target
        do {
            let request = try directory.editViewer(target: target, revision: viewer.revision, favorite: viewer.favorite,
                                                   rating: viewer.rating, lyricOffsetMs: offset, dialogue: viewer.dialogue)
            let result = try await connection.send(request)
            guard valid(visit), screen.playback === player, screen.detail?.summary.target == target,
                  case .detail(let saved) = result.value, saved.summary.target == target,
                  saved.media?.viewer?.lyricOffsetMs == offset else { return false }
            screen.detail = saved
            return true
        } catch {
            if valid(visit), screen.playback === player,
               case NativeRequestError.http(let status) = error, [401, 403, 404, 410].contains(status) {
                revoke()
            }
            return false
        }
    }

    private func clear(_ notice: String?, kind: NoticeKind = .warning) {
        screen.playback?.stop()
        directory = nil
        pages.removeAll()
        lineup = CatalogLineupHandle()
        managing = false
        next = nil
        screen = Screen(visit: navigation.reset(), notice: notice, noticeKind: kind)
    }

    func close() {
        if closed { return }
        closed = true
        clear(nil)
    }

    func revoke(_ kind: NoticeKind = .warning) {
        guard !closed else { return }
        if output {
            listeningStore?.stopListening(self)
            connection.data.recheckCatalogAccess(connection.session)
            return
        }
        clear("The server could no longer confirm access. Refresh to check your libraries.", kind: kind)
        connection.data.recheckCatalogAccess(connection.session)
    }

    func cover(_ title: CatalogTitle, shown: CatalogVisit) async -> Data? {
        guard valid(shown), let directory, title.coverPath != nil else { return nil }
        do {
            let bytes = try await connection.cover(title, directory: directory)
            return valid(shown) ? bytes : nil
        } catch NativeRequestError.http(let status) where status == 401 || status == 403 {
            if valid(shown) { revoke() }
        } catch {}
        return nil
    }

    func discoveries(_ query: String?) async throws -> [CatalogShelf] {
        if directory == nil { await act(.refresh, shown: screen.visit, background: true) }
        guard current, let directory, browseLibraries.contains(where: { !$0.isPrivate }) else { return [] }
        let visit = screen.visit
        let reply = try await connection.send(directory.discover(query: query))
        guard valid(visit), case .shelves(let rows) = reply.value else { return [] }
        return rows
    }

    func revealTheme(_ link: CatalogTheme, shown: CatalogVisit) async {
        let key = link.song.target
        guard valid(shown), !screen.busy, screen.playback == nil,
              screen.detail?.themes.contains(where: { $0.song.target == key && $0.role == link.role }) == true,
              browseLibraries.contains(where: { $0.id == key.library && $0.family == "music" }) else { return }
        deselect()
        guard let parent = navigation.push(from: screen.visit.serial, route: .titles(library: key.library)) else { return }
        screen = screen.reread(parent)
        await act(.go(.detail(library: key.library, item: key.item)), shown: parent)
    }

    func watch(opening: CatalogTarget? = nil, selectRegular: Bool = false) async {
        if screen.visit.route == .libraries { await act(.refresh, shown: screen.visit, background: true) }
        if let target = opening, current, screen.playback == nil,
           browseLibraries.contains(where: { !$0.isPrivate && $0.id == target.library }) {
            deselect()
            if let parent = navigation.push(from: screen.visit.serial, route: .titles(library: target.library)) {
                screen = screen.reread(parent)
                await act(.go(.detail(library: target.library, item: target.item)), shown: parent)
            }
        }
        if opening == nil, selectRegular, current, screen.visit.route == .libraries, !screen.busy,
           !screen.libraries.contains(where: { $0.enabled && ["movies", "tvshows", "series"].contains($0.family) }),
           let folder = browseLibraries.first(where: { !$0.isPrivate }) {
            await select(folder)
        }
        while current && (screen.controls != nil || !browseLibraries.isEmpty) && !Task.isCancelled {
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            guard current else { break }
            guard !screen.busy, screen.controls != nil || !browseLibraries.isEmpty else { continue }
            switch screen.visit.route {
            case .libraries, .titles, .children, .detail: await act(.check, shown: screen.visit)
            case .create, .sharing:
                // Probe only the editor's read handle. Preserve the cursor
                // and typed input while checking the account's authority.
                let shown = screen.visit
                if let read = pages.last {
                    do { _ = try await connection.send(read) }
                    catch { if valid(shown) { revoke() } }
                }
            case .playing: break
            }
        }
        if !current { close() }
    }

    private func request(_ screen: Screen) throws -> CatalogRequestHandle {
        if screen.visit.route == .libraries { return try CatalogRequestHandle.directory(grant: connection.grant) }
        guard let directory else { throw NativeRequestError.stale }
        switch screen.visit.route {
        case .create:
            if let preset = screen.preset { return try directory.sources(family: preset, parent: screen.parent) }
            return try directory.folders(parent: screen.parent)
        case .children(let library, let parent, let scheme):
            return try directory.children(parent: CatalogTarget(library: library, item: parent), scheme: scheme)
        case .titles(let library):
            if managing { return try CatalogRequestHandle.directory(grant: connection.grant) }
            if let profile = animeProfile(library) {
                let shelf = profile.family == "movies" ? "films" : "series"
                return try directory.browse(library: library, view: shelf, query: screen.search)
            }
            if screen.libraries.contains(where: { $0.id == library && ["music", "mixed_video"].contains($0.family) }) {
                return try directory.browse(library: library, view: screen.shelf, query: screen.search)
            }
            return try directory.page(library: library, limit: 12)
        case .sharing(let library): return try directory.people(library: library, username: screen.query)
        case .detail(let library, let item):
            return try directory.detail(target: CatalogTarget(library: library, item: item))
        case .playing, .libraries: throw NativeRequestError.stale
        }
    }

    @ObservationIgnored private var gridRoute: CatalogRoute?

    private func first(_ model: Screen) throws -> CatalogRequestHandle {
        let read = try request(model)
        // Detail and playback sit above the current grid. Keep the read
        // cursor so Back can revalidate precisely that page.
        if case .detail = model.visit.route { return read }
        gridRoute = model.visit.route
        pages = [read]
        return read
    }

    private var orderWindow: CatalogWindow? {
        lineup.queuePage()
    }

    private func playTarget(_ target: CatalogTarget, from visit: CatalogVisit, position: UInt64?) async {
        guard valid(visit) else { return }
        let route = CatalogRoute.detail(library: target.library, item: target.item)
        await act(.go(route), shown: visit)
        guard current, screen.visit.route == route, screen.visit.serial == visit.serial + 1,
              screen.detail?.summary.target == target, screen.detail?.choices.contains(where: { $0.playable }) == true else { return }
        await act(.play(replay: false, position: position), shown: screen.visit)
    }

    func playlists(_ action: CatalogListAction, shown: CatalogVisit, nextPage: CatalogRequestHandle? = nil)
        async throws -> (CatalogPlaylists, CatalogRequestHandle?) {
        guard let directory, let library = selected?.id, valid(shown), !shelves.isEmpty else {
            throw NativeRequestError.stale
        }
        do {
            let request = try nextPage ?? directory.playlists(library: library, action: action)
            let result = try await connection.send(request)
            guard valid(shown), case .playlists(let page) = result.value, page.library == library
            else { throw NativeRequestError.stale }
            return (page, result.next)
        } catch {
            if valid(shown) {
                switch error {
                case NativeRequestError.http(let status) where [401,403,410].contains(status): revoke()
                case NativeRequestError.stale, NativeRequestError.notReady: revoke()
                default: break
                }
            }
            throw error
        }
    }

    var queuedTitles: [CatalogTarget] {
        let count = Int(lineup.window(start: 0, limit: 0).total)
        guard (1...2048).contains(count) else { return [] }
        return stride(from: 0, to: count, by: 100).flatMap { start in
            lineup.window(start: UInt32(start), limit: 100).rows.map { $0.title.target }
        }
    }

    func tunePlaylist(_ playlist: CatalogPlaylist, shown: CatalogVisit) -> Bool {
        guard valid(shown), selected?.id == playlist.library, let access = playlist.access,
              let party = listeningStore?.catalogPlayer?.party else { return false }
        return party.tunePlaylist(access.station, kbps: audioKbps, leveling: leveling)
    }

    func playPlaylist(_ playlist: CatalogPlaylist, entry: String?, shown: CatalogVisit) async {
        guard valid(shown), selected?.id == playlist.library else { return }
        await playOrder("", playlist: playlist, entry: entry)
    }

    func canEnqueue(_ detail: CatalogDetail) -> Bool {
        guard current, !screen.busy, selected?.family == "music", screen.detail == detail,
              let output = listeningStore?.listening, output !== self, output.current,
              output.connection.session == connection.session,
              output.selected?.id == detail.summary.target.library,
              let player = output.screen.playback, player.plan?.playlistGroup() != true else { return false }
        return (detail.summary.kind == "music.recording" && detail.summary.available)
            || detail.orderings.contains(where: { ["album", "songs", "videos", "music_videos"].contains($0) })
    }

    func enqueue(_ shown: CatalogVisit, next: Bool) async {
        guard valid(shown), let directory, let detail = screen.detail, canEnqueue(detail),
              let output = listeningStore?.listening else { return }
        let playing = output.screen.visit
        let visit = navigation.refresh()
        screen.visit = visit
        screen.busy = true
        defer { if valid(visit) { screen.busy = false } }
        do {
            var rows = [CatalogTitle]()
            if detail.summary.kind == "music.recording" { rows.append(detail.summary) }
            else {
                guard let scheme = ["album", "songs", "videos", "music_videos"].first(where: detail.orderings.contains)
                else { throw FeatureRequestError.Invalid }
                var request: CatalogRequestHandle? = try directory.children(parent: detail.summary.target, scheme: scheme)
                while let call = request {
                    let answer = try await connection.send(call)
                    guard valid(visit) else { return }
                    guard case .children(let children) = answer.value, let titles = children.page?.titles,
                          !titles.isEmpty, rows.count + titles.count <= 32_768 else { throw FeatureRequestError.Invalid }
                    rows.append(contentsOf: titles)
                    request = answer.next
                }
            }
            guard output === listeningStore?.listening, output.valid(playing),
                  let active = output.screen.detail, let renderer = output.screen.playback,
                  renderer.plan?.playlistGroup() != true,
                  rows.allSatisfy({ $0.target.library == active.summary.target.library && $0.kind == "music.recording" })
            else { throw FeatureRequestError.Invalid }
            guard output.screen.playback?.cancelUpcoming() == true else { throw NativeRequestError.stale }
            if output.screen.order == nil {
                guard output.lineup.insert(titles: [active.summary], next: false) else { throw FeatureRequestError.Invalid }
            }
            guard output.lineup.enqueue(titles: rows, next: next) else { throw FeatureRequestError.Invalid }
            output.screen.order = output.orderWindow
            screen.noticeKind = .confirmation
            screen.notice = next ? "Playing next" : "Added to queue"
        } catch {
            guard valid(visit) else { return }
            switch error {
            case NativeRequestError.http(let code) where [401,403,404,410].contains(code): revoke()
            case NativeRequestError.stale, NativeRequestError.notReady: revoke()
            default: screen.notice = "Could not add to this queue. Check the current item."
            }
        }
    }

    private func resumeQueue(moving: Bool = false) async {
        guard let directory, let library = selected?.id, !screen.busy, screen.playback == nil,
              !shelves.isEmpty, screen.controls?.resumeQueue == true else { return }
        let visit = navigation.refresh()
        screen.visit = visit
        screen.busy = true
        do {
            var request = try moving ? directory.moveQueue(library: library) : directory.resumeQueue(library: library)
            while valid(visit) {
                let answer = try await connection.send(request)
                guard valid(visit) else { return }
                if let next = answer.next { request = next; continue }
                screen.busy = false
                if case .deviceQueue = answer.value {
                    screen.notice = "Open Devices to move the group, or choose Resume queue for your own copy."
                    return
                }
                guard case .queue(let order?, let position) = answer.value else {
                    screen.notice = "No unfinished queue in this library."
                    return
                }
                let index = order.window(start: 0, limit: 0).index
                guard let target = order.window(start: index, limit: 1).rows.first?.title.target
                else { throw NativeRequestError.undecodable }
                lineup = order
                await playTarget(target, from: visit, position: position ?? 0)
                return
            }
        } catch {
            guard valid(visit) else { return }
            screen.busy = false
            switch error {
            case NativeRequestError.http(let status) where [401,403,404,410].contains(status): revoke()
            case NativeRequestError.stale, NativeRequestError.notReady: revoke()
            default: screen.notice = "Could not resume the queue. Please refresh and retry."
            }
        }
    }

    private func playOrder(_ scheme: String, playlist: CatalogPlaylist? = nil, entry: String? = nil) async {
        let radio = playlist == nil && scheme == "radio" && screen.detail?.summary.kind.hasPrefix("music.") == true
        guard let directory, !screen.busy, screen.playback == nil, !shelves.isEmpty,
              radio || playlist != nil || screen.detail?.orderings.contains(scheme) == true else { return }
        let visit = navigation.refresh()
        screen.visit = visit
        screen.busy = true
        let list = CatalogLineupHandle()
        do {
            var request: CatalogRequestHandle?
            if let playlist {
                try list.usePlaylist(list: playlist)
                request = try directory.playlists(library: playlist.library, action: .read(list: playlist))
            } else if radio, let seed = screen.detail?.summary.target {
                request = try directory.browse(library: seed.library, view: "radio", query: seed.item)
            } else if let detail = screen.detail {
                request = try directory.children(parent: detail.summary.target, scheme: scheme)
            } else { throw FeatureRequestError.Invalid }
            var number: UInt64 = 0
            var start: UInt64?
            while let call = request {
                let answer = try await connection.send(call)
                guard valid(visit) else { return }
                let titles: [CatalogTitle]
                switch answer.value {
                case .page(let page) where radio:
                    titles = page.titles
                case .children(let children) where playlist == nil && !radio:
                    guard let page = children.page else { throw FeatureRequestError.Invalid }
                    titles = page.titles
                case .playlists(let page) where playlist != nil:
                    titles = page.entries.map { row in
                        number += 1
                        if row.id == entry { start = number }
                        return row.title
                    }
                default: throw FeatureRequestError.Invalid
                }
                guard list.insert(titles: titles, next: false) else { throw FeatureRequestError.Invalid }
                request = answer.next
            }
            guard let first = list.window(start: 0, limit: 1).rows.first?.title else { throw FeatureRequestError.Invalid }
            let target: CatalogTarget
            if entry != nil {
                guard let start, let chosen = list.choose(number: start) else { throw FeatureRequestError.Invalid }
                target = chosen
            } else {
                guard let chosen = first.available ? first.target : list.advance(previous: false, automatic: false)
                else { throw FeatureRequestError.Invalid }
                target = chosen
            }
            lineup = list
            screen.busy = false
            await playTarget(target, from: visit, position: first.kind == "music.recording" ? 0 : nil)
        } catch {
            guard valid(visit) else { return }
            screen.busy = false
            switch error {
            case NativeRequestError.http(let status) where [401,403,404,410].contains(status): revoke()
            case NativeRequestError.stale, NativeRequestError.notReady: revoke()
            default: screen.notice = "Could not load this order. Refresh and try again."
            }
        }
    }

    private func step(_ command: Step, shown: CatalogVisit) async {
        guard let player = screen.playback, let detail = screen.detail, !screen.busy,
              !shelves.isEmpty, !player.stopped else { return }
        let target: CatalogTarget?
        var start: UInt64? = detail.summary.kind == "music.recording" ? 0 : nil
        switch command {
        case .previous: target = lineup.advance(previous: true, automatic: false)
        case .next: target = lineup.advance(previous: false, automatic: false)
        case .ended: target = lineup.advance(previous: false, automatic: true)
        case .choose(let number): target = lineup.choose(number: number)
        case .switchCut(let item, let ms, let reading):
            guard let plan = player.plan, player.watchParty?.controlling != true,
                  let related = detail.media?.related.first(where: { $0.item == item }) else { return }
            start = lineup.switchTime(plan: plan, source: detail.summary.target, destination: related, clock: ms, reading: reading)
            target = CatalogTarget(library: detail.summary.target.library, item: item)
        }
        guard let target else {
            if case .ended = command { await act(.back, shown: shown) }
            return
        }
        guard let previous = navigation.back(from: shown.serial),
              let parent = navigation.back(from: previous.serial) else { return }
        player.stop()
        screen = screen.reread(parent)
        await playTarget(target, from: parent, position: start)
    }

    func act(_ command: Command, shown: CatalogVisit, background: Bool = false) async {
        guard valid(shown) else { return }
        if output, case .back = command {
            listeningStore?.stopListening(self)
            return
        }
        switch command {
        case .resumeQueue: await resumeQueue(); return
        case .moveQueue: await resumeQueue(moving: true); return
        case .order(let scheme): await playOrder(scheme); return
        case .step(let choice): await step(choice, shown: shown); return
        case .queuePage(let offset):
            guard screen.playback != nil else { return }
            lineup.browseQueue(offset: offset)
            screen.order = orderWindow
            return
        case .skipThemes(let enabled):
            guard screen.playback != nil, screen.detail?.summary.kind == "tv.episode" else { return }
            lineup.setSkipThemes(enabled: enabled)
            screen.order = orderWindow
            return
        case .shuffle, .repeatMode, .undoQueue, .sleep, .playNext, .remove, .earlier:
            guard screen.playback?.cancelUpcoming() == true else { return }
            switch command {
            case .shuffle: lineup.shuffle(seed: UInt64.random(in: 0...UInt64.max))
            case .repeatMode: _ = lineup.cycle()
            case .undoQueue: _ = lineup.undo()
            case .playNext(let number): _ = lineup.playNext(number: number)
            case .sleep(let minutes):
                guard output else { return }
                _ = lineup.setSleep(minutes: minutes)
            case .remove(let number): _ = lineup.remove(number: number)
            case .earlier(let number, let target): _ = lineup.moveBefore(number: number, target: target)
            default: return
            }
            screen.order = orderWindow
            return
        default: break
        }
        let checking: Bool
        if case .check = command { checking = true } else { checking = false }
        let failure: NoticeKind = checking || background ? .warning : .failedAction
        let visit: CatalogVisit
        if case .back = command {
            guard let parent = navigation.back(from: shown.serial) else {
                close()
                dismiss()
                return
            }
            screen.playback?.stop()
            visit = parent
        } else {
            guard !screen.busy, screen.playback == nil else { return }
            if case .playTitle(let title) = command {
                let target = title.target
                let route = CatalogRoute.detail(library: target.library, item: target.item)
                guard selected?.id == target.library, screen.page?.titles.contains(title) == true,
                      let child = navigation.push(from: shown.serial, route: route) else { return }
                visit = child
            } else if case .adding(let preset) = command {
                guard canAdd(preset), let child = navigation.push(from: shown.serial, route: .create) else { return }
                visit = child
            } else if case .go(let route) = command {
                guard let child = navigation.push(from: shown.serial, route: route) else { return }
                visit = child
            } else if checking {
                // A background access check must not disable controls or
                // retire artwork reads. Any intervening navigation wins.
                visit = shown
            } else { visit = navigation.refresh() }
        }
        var model = screen.reread(visit)
        if case .adding(let preset) = command { model.preset = preset }
        if checking {
            model.notice = screen.notice
            model.noticeKind = screen.noticeKind
        } else {
            screen = model
            screen.busy = true
        }
        do {
            let call: CatalogRequestHandle
            var create = false
            switch command {
            case .back:
                if case .detail = shown.route, gridRoute == visit.route, let last = pages.last {
                    call = last
                } else { call = try first(model) }
            case .next:
                guard let next else { throw FeatureRequestError.Invalid }
                pages.append(next)
                call = next
            case .previous:
                guard pages.count > 1 else { throw FeatureRequestError.Invalid }
                pages.removeLast()
                call = pages[pages.count - 1]
            case .browse(let view, let text):
                guard case .titles = visit.route,
                      shelves.contains(view) || (animeProfile(selected?.id) != nil && view == "library"),
                      text.utf8.count <= 256 else {
                    throw FeatureRequestError.Invalid
                }
                model.shelf = view
                model.search = text.trimmingCharacters(in: .whitespacesAndNewlines)
                model.page = nil
                call = try first(model)
            case .folders(let parent):
                model.parent = parent
                call = try first(model)
            case .people(let query):
                model.query = query
                call = try first(model)
            case .scan:
                guard case .titles(let library) = visit.route, let directory,
                      managed.contains(where: { $0.id == library }), screen.controls?.scan == true
                else { throw FeatureRequestError.Invalid }
                call = try directory.scan(library: library)
            case .share(let recipient):
                guard case .sharing(let library) = visit.route, let directory,
                      managed.contains(where: { $0.id == library }), model.people.contains(recipient) else {
                    throw FeatureRequestError.Invalid
                }
                call = try directory.share(library: library, recipient: recipient, shared: !recipient.shared)
            case .create(let name, let roots):
                guard canAdd(model.preset), visit.route == .create, let directory else { throw FeatureRequestError.Invalid }
                if let preset = model.preset {
                    call = try directory.add(family: preset, name: name, roots: roots)
                } else {
                    call = try directory.create(name: name, roots: roots)
                }
                create = true
            case .room(let room, let action, let destination):
                guard let directory, let detail = model.detail, detail.media?.rooms.contains(room) == true else {
                    throw FeatureRequestError.Invalid
                }
                if let destination {
                    guard action == .transfer, detail.media?.rooms.contains(destination) == true else {
                        throw FeatureRequestError.Invalid
                    }
                    call = try directory.transferRoom(target: detail.summary.target, source: room, destination: destination)
                } else {
                    call = try directory.room(target: detail.summary.target, room: room, action: action)
                }
            case .episodeTitles:
                guard let directory, let detail = model.detail, detail.summary.kind == "tv.series",
                      let viewer = detail.media?.viewer else { throw FeatureRequestError.Invalid }
                call = try directory.episodeTitles(target: detail.summary.target, viewer: viewer, hide: !viewer.hideEpisodeTitles)
            case .chooseOrder(let scheme):
                guard let directory, let detail = model.detail, let v = detail.media?.viewer,
                      ["tv.series", "tv.franchise"].contains(detail.summary.kind), detail.orderings.contains(scheme)
                else { throw FeatureRequestError.Invalid }
                call = try directory.chooseOrder(target: detail.summary.target, viewer: v, scheme: scheme)
            case .editViewer(let favorite, let rating, let offset, let dialogue):
                guard let directory, let detail = model.detail, let v = detail.media?.viewer else {
                    throw FeatureRequestError.Invalid
                }
                call = try directory.editViewer(target: detail.summary.target, revision: v.revision,
                    favorite: favorite, rating: rating, lyricOffsetMs: offset, dialogue: dialogue)
            case .inspect, .play:
                try await open(command, model)
                return
            case .check:
                switch visit.route {
                case .titles(let library), .children(let library, _, _):
                    if let page = model.page, let directory {
                        call = try directory.changes(library: library, after: page.revision)
                    } else { call = try first(model) }
                default: call = try request(model)
                }
            default: call = try first(model)
            }
            var answer = try await connection.send(call, changesAccess: create)
            guard valid(visit) else { return }
            var reload = false
            switch answer.value {
            case .managed(let result):
                switch result {
                case .created:
                    // The native session verifies again on a creation, even
                    // if its acknowledgement never reaches this view.
                    clear("Library created. Waiting for verified library access.", kind: .confirmation)
                    return
                case .scanned(_, let counts):
                    model.noticeKind = .confirmation
                    let review = counts.awaitingReview == 0 ? "" : " · \(counts.awaitingReview) awaiting approval in Review"
                    model.notice = "Scan finished. \(counts.published) changed · \(counts.unchanged) unchanged · \(counts.unavailable) unavailable · \(counts.quarantined) skipped · \(counts.warnings) warnings\(review)"
                    reload = true
                case .shared(_, _, let shared):
                    model.noticeKind = .confirmation
                    model.notice = shared ? "Access granted." : "Access revoked."
                    model.people = []
                    reload = true
                default: break
                }
            case .changes(let changes):
                if !changes.reset && changes.head == model.page?.revision {
                    return
                }
                reload = true
            default: break
            }
            if reload {
                let read = try request(model)
                answer = try await connection.send(read)
                guard valid(visit) else { return }
                pages = [read]
            }
            next = answer.next
            model.earlier = pages.count > 1
            model.more = next != nil
            switch answer.value {
            case .directory(let session):
                guard let controls = try? session.controls(current: connection.grant) else {
                    throw NativeRequestError.http(status: 426)
                }
                model.controls = controls
                model.libraries = try session.libraries(current: connection.grant)
                directory = session
            case .children(let window):
                guard let page = window.page else { throw NativeRequestError.undecodable }
                model.page = page
            case .page(let page): model.page = page
            case .detail(let detail): model.detail = detail
            case .managed(let result):
                switch result {
                case .folders(let parent, let entries):
                    model.parent = parent
                    model.sources = entries
                case .people(_, let entries): model.people = entries
                default: throw NativeRequestError.undecodable
                }
            default: throw NativeRequestError.undecodable
            }
            guard valid(visit) else { return }
            if checking {
                guard reload || model.libraries != screen.libraries || model.controls != screen.controls ||
                        model.page != screen.page || model.detail != screen.detail else { return }
                model.visit = navigation.refresh()
            }
            screen = model
            if case .playTitle(let title) = command, let detail = model.detail,
               detail.summary.target == title.target, detail.summary.available,
               detail.choices.contains(where: { $0.playable }) {
                await act(.play(replay: title.kind == "music.recording" && detail.media?.video != true), shown: visit)
            }
        } catch {
            guard !closed, navigation.visit() == visit else { return }
            guard current else { close(); return }
            switch error {
            case NativeRequestError.http(status: 426):
                // An absent or older service contributes no library choices.
                clear(nil)
            case NativeRequestError.http(let status) where [401, 403, 404, 409, 410].contains(status):
                revoke(failure)
            case is FeatureRequestError, NativeRequestError.http(status: 422):
                model.noticeKind = failure
                model.notice = visit.route == .create ? "Check the name and choose separate folders." : "This action is unavailable for this title."
                screen = model
            case is ResponseError:
                clear("The server response could not be verified. Refresh your libraries.", kind: failure)
                connection.data.recheckCatalogAccess(connection.session)
            default:
                clear("The server could not confirm the request. Refresh to check the result.", kind: failure)
            }
        }
    }

    /// Only the music output survives a route change. It has its own
    /// navigation token and queue, never the browsing form or its selection.
    private func outputBrowser(_ store: BrowseStore, _ model: Screen, _ detail: CatalogDetail) throws -> CatalogBrowser {
        let session = connection.session
        let browser = CatalogBrowser(connection: connection, permitted: { [weak store] in
            guard let store else { return false }
            return store.authority == session.scope.authority && store.features?.session == session
                && store.catalogPlayer?.presented != true
        }, viewing: { _, _, _, _ in false }, dismiss: {})
        browser.listeningStore = store
        browser.output = true
        browser.audioKbps = audioKbps
        browser.leveling = leveling
        browser.directory = directory
        let target = detail.summary.target
        let nav = browser.navigation
        guard browser.current,
              let titles = nav.push(from: nav.visit().serial, route: .titles(library: target.library)),
              let page = nav.push(from: titles.serial, route: .detail(library: target.library, item: target.item))
        else { throw NativeRequestError.stale }
        browser.lineup = lineup
        lineup = CatalogLineupHandle()
        browser.screen = Screen(visit: page, controls: model.controls, libraries: model.libraries,
                                detail: detail, shelf: model.shelf, search: model.search)
        return browser
    }

    /// The channel keeps its own presentation layer. Bind the same detail,
    /// track preferences, read permit and writer as a play from the library.
    func enterProgramme(_ item: ContentId, position: UInt64) async throws {
        guard current, item.kind == .movie || item.kind == .episode else { throw NativeRequestError.stale }
        let grant = connection.grant
        let answer = try await connection.send(CatalogRequestHandle.directory(grant: grant))
        guard current, case .directory(let session) = answer.value else { throw NativeRequestError.stale }
        let controls = try session.controls(current: grant)
        let libraries = try session.libraries(current: grant)
        guard libraries.contains(where: { $0.enabled && $0.family == "mixed_video" }) else {
            throw NativeRequestError.stale
        }
        let lookup = try session.collectionVideo(kind: item.kind == .movie ? "movie" : "episode", member: item.mediaId)
        let result = try await connection.send(lookup)
        guard current, case .detail(let detail) = result.value, detail.collectionVideo == item.mediaId,
              libraries.contains(where: { $0.enabled && $0.family == "mixed_video" && $0.id == detail.summary.target.library })
        else { throw NativeRequestError.stale }
        directory = session
        let key = detail.summary.target
        guard let titles = navigation.push(from: screen.visit.serial, route: .titles(library: key.library)),
              let page = navigation.push(from: titles.serial, route: .detail(library: key.library, item: key.item))
        else { throw NativeRequestError.stale }
        screen = Screen(visit: page, controls: controls, libraries: libraries, detail: detail)
        try await open(.play(replay: true, position: position), screen)
        guard current, let opened = screen.playback, opened.playback.video,
              opened.playback.durationMs.map({ position < $0 }) ?? true else {
            close()
            throw NativeRequestError.stale
        }
    }

    /// Use the same catalog player as a library tap. Keep the room target
    /// through both reads and verify it once more before taking the display.
    func enterParty(_ store: BrowseStore, target: PartyTarget, programme: PartyProgramme? = nil,
                    position: @MainActor () -> UInt64,
                    currentRequest: @escaping @MainActor () -> Bool) async throws {
        guard current, currentRequest(), store.listening == nil else { throw NativeRequestError.stale }
        let grant = connection.grant
        let response = try await connection.send(CatalogRequestHandle.directory(grant: grant))
        guard current, currentRequest(), case .directory(let session) = response.value else {
            throw NativeRequestError.stale
        }
        let controls = try session.controls(current: grant)
        let libraries = try session.libraries(current: grant)
        let playlist = programme?.live?.playlist
        let lookup: CatalogRequestHandle
        if let playlist {
            lookup = try session.detail(target: CatalogTarget(library: playlist.library, item: target.item))
        } else {
            lookup = try session.selectedVideo(item: target.item, file: target.file, episode: target.episode)
        }
        let family = playlist == nil ? "mixed_video" : "music"
        let answer = try await connection.send(lookup)
        guard current, currentRequest(), case .detail(let detail) = answer.value,
              libraries.contains(where: { $0.enabled && $0.family == family && $0.id == detail.summary.target.library })
        else { throw NativeRequestError.stale }
        directory = session
        listeningStore = store
        output = true
        expectedVideo = target
        expectedProgramme = programme
        stillJoining = currentRequest
        defer { stillJoining = nil; expectedVideo = nil; expectedProgramme = nil }
        let key = detail.summary.target
        guard let titles = navigation.push(from: screen.visit.serial, route: .titles(library: key.library)),
              let page = navigation.push(from: titles.serial, route: .detail(library: key.library, item: key.item))
        else { throw NativeRequestError.stale }
        screen = Screen(visit: page, controls: controls, libraries: libraries, detail: detail)
        try await open(.play(replay: true, position: position()), screen)
        guard currentRequest(), current, screen.playback?.partyTarget == target else {
            close()
            throw NativeRequestError.stale
        }
        store.listen(self)
    }

    private func attach(_ player: CatalogPlayer, to model: Screen, detail: CatalogDetail) throws {
        let target = detail.summary.target
        let route = CatalogRoute.playing(library: target.library, item: target.item)
        guard let playing = navigation.push(from: model.visit.serial, route: route) else {
            player.stop()
            throw NativeRequestError.stale
        }
        if let expectedVideo, (player.partyTarget != expectedVideo || stillJoining?() != true ||
            listeningStore?.listening != nil || listeningStore?.catalogPlayer?.party == nil) {
            player.stop()
            throw NativeRequestError.stale
        }
        if let party = listeningStore?.catalogPlayer?.party, player.partyTarget != nil {
            player.registerVideo(party, guest: expectedVideo != nil) { [weak self, weak player] in
                guard let self, let player, self.screen.playback === player else { return }
                await self.act(.back, shown: self.screen.visit)
            }
        }
        if expectedVideo == nil && model.controls?.resumeQueue == true && !shelves.isEmpty {
            if lineup.window(start: 0, limit: 0).total == 0 {
                _ = lineup.insert(titles: [detail.summary], next: false)
            }
            player.playingOrder = lineup
            if detail.summary.kind == "music.recording" {
                player.queueParty = listeningStore?.catalogPlayer?.party
                player.playAcrossDevices = { [weak self, weak player] in
                    guard let self, let player, self.screen.playback === player,
                          let party = self.listeningStore?.catalogPlayer?.party else { return false }
                    return party.playQueue(player, kbps: self.audioKbps, leveling: self.leveling)
                }
            }
        }
        screen = Screen(visit: playing, controls: model.controls, libraries: model.libraries,
                        detail: detail, shelf: model.shelf, search: model.search, playback: player, order: orderWindow)
        guard output else { return }
        player.sleepDue = { [weak self, weak player] in
            guard let self, let player, self.screen.playback === player, self.screen.order?.sleepMinutes != nil,
                  self.lineup.takeSleepPause() else { return false }
            self.screen.order = self.orderWindow
            return true
        }
        if player.playback.video {
            listeningStore?.showingMusic = true
            return
        }
        let group = expectedProgramme?.live?.playlist != nil
        let skip: @MainActor (Bool) -> Void = { [weak self, weak player] previous in
            if group {
                guard let player, let party = player.watchParty, party.catalog === player, party.controlling else { return }
                party.channelStep(previous: previous)
                return
            }
            guard let self, let player, let queue = self.screen.order, self.screen.playback === player,
                  queue.repeat == .all || (previous ? queue.index > 0 : queue.index + 1 < queue.total)
            else { return }
            self.finishMusic(player, previous ? .previous : .next)
        }
        player.artwork = { [weak self, weak player] in
            guard let self, let player, self.screen.playback === player, let title = self.screen.detail?.summary
            else { return nil }
            return await self.cover(title, shown: self.screen.visit)
        }
        player.startListening(title: detail.summary.title, artist: detail.media?.artists.joined(separator: " · "),
                              step: skip, upcoming: { [weak self] in
            guard !group else { return nil }
            return try await self?.prepareRecording()
        }, completed: { [weak self, weak player] in
            guard let self, let player, self.screen.playback === player else { return }
            if group {
                guard let party = player.watchParty, party.catalog === player, party.controlling else { return }
                party.browse(finished: true)
                Task { _ = await player.closePartyVideo() }
                return
            }
            self.finishMusic(player, .ended)
        }, revoke: { [weak self] in self?.revoke() })
    }

    private func prepareRecording() async throws -> CatalogPlayer.PreparedRecording? {
        let visit = screen.visit
        guard let directory, valid(visit), selected?.family == "music", let old = screen.detail,
              let media = old.media, !media.video, let rate = media.sampleRate, rate > 0,
              let channels = media.channels, channels > 0, let from = screen.order?.current,
              let next = lineup.upcoming(), next.title.target != old.summary.target,
              next.title.target.library == old.summary.target.library else { return nil }
        let target = next.title.target
        let answer = try await connection.send(directory.detail(target: target))
        guard valid(visit), case .detail(let found) = answer.value,
              found.summary.target == target, found.summary.kind == "music.recording",
              let tags = found.media, !tags.video, tags.sampleRate == rate, tags.channels == channels
        else { return nil }
        let opened = try await connection.send(lineup.playFromQueue(session: directory, detail: found))
        guard valid(visit), case .opened(let original) = opened.value,
              try original.summary(current: connection.grant).target == target else { return nil }
        let plan = try audioKbps.map { try original.listeningAt(current: connection.grant, kbps: $0) } ?? original
        let playback = try plan.playback(current: connection.grant)
        guard !playback.video else { return nil }
        let verifiedAt = HostClock.sample().continuousUS
        let probe = try await connection.chunk(plan, part: playback.part, first: 0, last: 0)
        guard valid(visit), lineup.upcoming()?.number == next.number else { return nil }
        return CatalogPlayer.PreparedRecording(plan: plan, playback: playback, probe: probe,
                                              verifiedAt: verifiedAt, title: found.summary.title,
                                              artist: tags.artists.joined(separator: " · "), trim: trim(tags)) { [weak self] in
            guard let self, self.valid(visit), self.screen.visit == visit,
                  self.lineup.commitUpcoming(current: from, next: next.number),
                  let prior = self.navigation.back(from: visit.serial),
                  let parent = self.navigation.back(from: prior.serial),
                  let page = self.navigation.push(from: parent.serial, route: .detail(library: target.library, item: target.item)),
                  let playing = self.navigation.push(from: page.serial, route: .playing(library: target.library, item: target.item))
            else { return false }
            self.screen.visit = playing
            self.screen.detail = found
            self.screen.order = self.orderWindow
            return true
        }
    }

    private func finishMusic(_ player: CatalogPlayer, _ step: Step) {
        guard current, player === screen.playback, !player.leaving else { return }
        let visit = screen.visit
        Task { @MainActor [weak self, weak player] in
            guard let self, let player, self.valid(visit), player === self.screen.playback,
                  await player.finish(), self.valid(visit) else { return }
            await self.act(.step(step), shown: visit)
        }
    }

    private func open(_ command: Command, _ model: Screen) async throws {
        let visit = model.visit
        guard let directory, let detail = model.detail else { throw FeatureRequestError.Invalid }
        var file: String?
        let grant = connection.grant
        if case .play(let replay, let position) = command {
            let call: CatalogRequestHandle
            if let link = expectedProgramme?.live, let playlist = link.playlist {
                guard let occurrence = expectedProgramme?.occurrence, let target = expectedVideo,
                      playlist.library == detail.summary.target.library, target.item == detail.summary.target.item
                else { throw NativeRequestError.stale }
                call = try directory.playInGroup(detail: detail, station: link.channel, occurrence: occurrence,
                                                 rendition: playlist.rendition, file: target.file)
            } else {
                call = try lineup.playFromQueue(session: directory, detail: detail)
            }
            let answer = try await connection.send(call)
            guard valid(visit), case .opened(let plan) = answer.value else { throw NativeRequestError.stale }
            let summary = try plan.summary(current: grant)
            let target = detail.summary.target
            guard summary.target == target else { throw NativeRequestError.stale }
            if !summary.filmTicket {
                let rate = selected?.family == "music" && detail.summary.kind == "music.recording" && detail.media?.video == false
                    ? audioKbps : nil
                let sourcePlan = plan
                let plan = try rate.map { try sourcePlan.listeningAt(current: grant, kbps: $0) } ?? sourcePlan
                let playback = try plan.playback(current: grant)
                if playback.audioKbps != nil {
                    _ = try await connection.chunk(plan, part: playback.part, first: 0, last: 0)
                    guard valid(visit) else { return }
                }
                // The subsequent direct probe independently checks the grant.
                let available = playback.video && (selected?.family == "music" || selected?.family == "mixed_video")
                let files: [CatalogTextFile] = available ? ((try? await connection.subtitleFiles(plan, part: playback.part)) ?? []) : []
                guard valid(visit), !Task.isCancelled else { return }
                let verifiedAt = HostClock.sample().continuousUS
                let probe = try await connection.chunk(plan, part: playback.part, first: 0, last: 0)
                guard valid(visit) else { return }
                var start = position
                if let claim = try lineup.claimMove(current: grant, plan: plan) {
                    // An aligned change stays inside this output browser.
                    // A device transfer cannot displace another player.
                    let currentOutput = listeningStore?.listening
                    guard currentOutput == nil || (output && currentOutput === self) else {
                        throw NativeRequestError.notReady
                    }
                    let confirmed = try await connection.send(claim)
                    guard valid(visit), listeningStore?.listening === currentOutput,
                          case .queue(nil, let location?) = confirmed.value
                    else { throw NativeRequestError.stale }
                    start = location
                }
                let player = try CatalogPlayer(connection: connection, plan: plan, playback: playback, probe: probe,
                                              verifiedAt: verifiedAt, replay: replay, startMs: start,
                                              trim: trim(detail.media), dialogue: detail.media?.viewer?.dialogue ?? detail.media?.viewer?.inheritedDialogue,
                                              files: files)
                if let store = listeningStore, !output {
                    if let old = store.listening?.screen.playback {
                        guard await old.finish(), valid(visit), store.listening?.screen.playback === old else {
                            player.stop()
                            throw NativeRequestError.stale
                        }
                    }
                    if !playback.video && selected?.family == "music" && detail.summary.kind == "music.recording" {
                        let browser = try outputBrowser(store, model, detail)
                        try browser.attach(player, to: browser.screen, detail: detail)
                        store.listen(browser)
                        screen = model
                        screen.busy = false
                        return
                    }
                    store.stopListening()
                }
                try attach(player, to: model, detail: detail)
                return
            }
            guard summary.partCount == 1,
                  let part = try plan.parts(current: grant, start: 0, count: 1).first else {
                throw FeatureRequestError.Unsupported
            }
            file = part.asset
        }
        let ref = try directory.reference(current: grant, title: detail.summary)
        let resolved = try await connection.data.resolve([ref], in: connection.session)
        guard valid(visit), let item = resolved[ref], item.libraryId == detail.summary.target.library,
              let route = item.detailRoute else { throw NativeRequestError.stale }
        if let file, animeProfile(route.library.value)?.family == "tvshows", let seriesPlayer {
            guard case .play(let replay, _) = command, route.kind == .episode else { throw NativeRequestError.stale }
            let started = await seriesPlayer(route, file, replay, { self.valid(visit) })
            if navigation.visit() == visit, !closed {
                screen.busy = false
                if !started {
                    screen.noticeKind = .failedAction
                    screen.notice = "The episode changed or is unavailable. Refresh and try again."
                }
            }
            return
        }
        if await viewing(route, file, detail.summary.title, { self.valid(visit) }) {
            close()
            dismiss()
        } else if valid(visit) {
            screen = model
            screen.noticeKind = .failedAction
            screen.notice = "This title is no longer available. Refresh and try again."
        }
    }
}
