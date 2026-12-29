import Foundation
import Observation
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
        case go(CatalogRoute), playTitle(CatalogTitle), play(replay: Bool)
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
        var sources = [CatalogSource]()
        var people = [CatalogRecipient]()
        var playback: CatalogPlayer?
        var busy = false
        var earlier = false
        var more = false
        var notice: String?
        var noticeKind: NoticeKind = .failedAction

        func reread(_ visit: CatalogVisit) -> Self {
            var result = Self(visit: visit, controls: controls, libraries: libraries)
            if self.visit.route == visit.route {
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
    private let viewing: Viewing
    private let dismiss: @MainActor () -> Void
    private let permitted: @MainActor () -> Bool
    private let navigation: CatalogNavigationHandle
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

    var selected: CatalogFolder? {
        let id: String
        switch screen.visit.route {
        case .titles(let library), .detail(let library, _), .playing(let library, _), .sharing(let library):
            id = library
        default: return nil
        }
        return personalLibraries.first { $0.id == id }
    }

    var canCreate: Bool { current && connection.session.fullAccess && screen.controls?.create == true }

    var managed: [CatalogFolder] {
        guard connection.session.fullAccess, let controls = screen.controls else { return [] }
        return personalLibraries.filter { controls.owned.contains($0.id) }
    }

    /// Switching the common picker invalidates every old request, even a
    /// pending detail or scan. Keep only the already verified directory.
    func deselect() {
        guard current, screen.playback == nil else { return }
        pages.removeAll()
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
        guard personalLibraries.contains(folder), screen.playback == nil else { return }
        deselect()
        await act(.go(.titles(library: folder.id)), shown: screen.visit)
    }

    func show(_ title: CatalogTitle, from shown: CatalogVisit, play: Bool = false) async {
        guard valid(shown), screen.page?.titles.contains(title) == true,
              selected?.id == title.target.library else { return }
        let route = CatalogRoute.detail(library: title.target.library, item: title.target.item)
        await act(play ? .playTitle(title) : .go(route), shown: shown)
    }

    private func valid(_ visit: CatalogVisit) -> Bool {
        current && navigation.visit() == visit && !Task.isCancelled
    }

    private func clear(_ notice: String?, kind: NoticeKind = .warning) {
        screen.playback?.stop()
        directory = nil
        pages.removeAll()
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

    func watch() async {
        if screen.visit.route == .libraries { await act(.refresh, shown: screen.visit, background: true) }
        while current && screen.controls != nil && !Task.isCancelled {
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            guard current else { break }
            guard !screen.busy, screen.controls != nil else { continue }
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
        case .create: return try directory.folders(parent: screen.parent)
        case .children(let library, let parent, let scheme):
            return try directory.children(parent: CatalogTarget(library: library, item: parent), scheme: scheme)
        case .titles(let library):
            if managing { return try CatalogRequestHandle.directory(grant: connection.grant) }
            return try directory.page(library: library, limit: 12)
        case .sharing(let library): return try directory.people(library: library, username: screen.query)
        case .detail(let library, let item):
            return try directory.detail(target: CatalogTarget(library: library, item: item))
        case .playing, .libraries: throw NativeRequestError.stale
        }
    }

    private func first(_ model: Screen) throws -> CatalogRequestHandle {
        let read = try request(model)
        // Detail and playback sit above the current grid. Keep the read
        // cursor so Back can revalidate precisely that page.
        if case .detail = model.visit.route { return read }
        pages = [read]
        return read
    }

    func act(_ command: Command, shown: CatalogVisit, background: Bool = false) async {
        guard valid(shown) else { return }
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
                if case .detail(let prior, _) = shown.route, case .titles(let library) = visit.route,
                   library == prior, let last = pages.last {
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
                guard canCreate, visit.route == .create, let directory else { throw FeatureRequestError.Invalid }
                call = try directory.create(name: name, roots: roots)
                create = true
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
                    model.notice = "Scan finished. \(counts.published) changed · \(counts.unchanged) unchanged · \(counts.unavailable) unavailable · \(counts.quarantined) skipped · \(counts.warnings) warnings"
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
                await act(.play(replay: false), shown: visit)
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

    private func open(_ command: Command, _ model: Screen) async throws {
        let visit = model.visit
        guard let directory, let detail = model.detail else { throw FeatureRequestError.Invalid }
        var file: String?
        let grant = connection.grant
        if case .play(let replay) = command {
            let answer = try await connection.send(directory.play(detail: detail, rendition: nil))
            guard valid(visit), case .opened(let plan) = answer.value else { throw NativeRequestError.stale }
            let summary = try plan.summary(current: grant)
            let target = detail.summary.target
            guard summary.target == target else { throw NativeRequestError.stale }
            if !summary.filmTicket {
                let playback = try plan.playback(current: grant)
                let verifiedAt = HostClock.sample().continuousUS
                let probe = try await connection.chunk(plan, part: playback.part, first: 0, last: 0)
                guard valid(visit) else { return }
                let player = try CatalogPlayer(connection: connection, plan: plan, playback: playback, probe: probe,
                                              verifiedAt: verifiedAt, replay: replay)
                let route = CatalogRoute.playing(library: target.library, item: target.item)
                guard let playing = navigation.push(from: visit.serial, route: route) else { return }
                screen = Screen(visit: playing, controls: model.controls, libraries: model.libraries,
                                detail: detail, playback: player)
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
