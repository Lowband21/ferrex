import Foundation
import Observation
import FerrexConnectFfi
import FerrexFoundation

/// Avoid blocking the main actor or exposing a file URL to AVFoundation.
actor SavedFiles {
    nonisolated let storage: CatalogStorageHandle

    init(login: SessionVault.SavedLogin) throws {
        let manager = FileManager.default
        var directory = try manager.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                        appropriateFor: nil, create: true).appendingPathComponent("Downloads", isDirectory: true)
        try manager.createDirectory(at: directory, withIntermediateDirectories: true,
                                    attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try directory.setResourceValues(values)
        storage = try login.open(root: directory.path, quota: 256 * 1024 * 1024 * 1024)
    }

    func page(_ index: Int, _ list: String?) throws -> CatalogLocalPage {
        try storage.page(list: list, start: UInt32(index * 50), limit: 51)
    }

    func order(_ list: String?, _ index: Int, _ id: String) throws -> CatalogLocalOrder {
        try storage.order(list: list, at: UInt32(index), key: id)
    }

    func saveList(_ list: CatalogPlaylist, _ keys: [String]) throws {
        try storage.saveList(library: list.library, id: list.id, name: list.name, keys: keys,
                             recordListens: list.access?.recordListens != false)
    }

    func setLimit(_ gib: UInt16) throws { try storage.setLimit(gib: gib) }

    func removeList(_ id: String) throws { try storage.removeList(id: id) }

    func item(_ step: CatalogLocalStep) throws -> CatalogDownload { try storage.openItem(step: step) }
    func remove(_ id: String) throws { try storage.remove(key: id) }
    func erase() throws { try storage.erase() }
    func refresh(_ grant: FeatureGrant, _ ids: [String], _ days: UInt8) throws {
        try storage.reconcile(current: grant, enabled: ids, days: days)
    }
    func start(_ item: CatalogDownload, _ image: Data?, _ tracks: [CatalogSavedSubtitle]) throws -> CatalogDownloadEntry {
        try storage.beginWithSubtitles(manifest: item, cover: image, tracks: tracks)
    }
    func subtitles(_ key: String, _ permit: String) throws -> [CatalogSavedSubtitle] {
        try storage.subtitles(key: key, permit: permit)
    }
    func append(_ id: String, _ permit: String, _ offset: UInt64, _ data: Data) throws -> UInt64 {
        try storage.append(key: id, permit: permit, offset: offset, bytes: data)
    }
    func read(_ id: String, _ permit: String, _ first: Int64, _ last: Int64) throws -> Data {
        guard first >= 0, last >= first, last - first < 1024 * 1024 else { throw NativeRequestError.invalidPath }
        return try storage.read(key: id, permit: permit, offset: UInt64(first), count: UInt32(last - first + 1))
    }
    func save(_ step: CatalogLocalStep, _ permit: String, _ source: UInt64, _ played: UInt64, _ finished: Bool, _ settle: Bool) throws {
        try storage.checkpoint(step: step, permit: permit, sourceMs: source, playedMs: played, finished: finished, settle: settle)
    }
    func cover(_ key: String) throws -> Data? { try storage.cover(key: key) }
    func pending() throws -> CatalogOfflineEvent? { try storage.pending() }
    func deferUnavailable(_ id: String, _ status: UInt16) throws {
        try storage.deferUnavailable(operationId: id, status: status)
    }
    func acknowledge(_ receipt: CatalogSync) throws { try storage.acknowledge(receipt: receipt) }
}

@MainActor
final class SavedSource {
    let login: SessionVault.SavedLogin
    let step: CatalogLocalStep
    var key: String { step.key }
    let item: CatalogDownload
    let owner: NativeAuthorityOwner
    let files: SavedFiles
    let subtitles: [CatalogSavedSubtitle]
    init(_ login: SessionVault.SavedLogin, _ step: CatalogLocalStep, _ item: CatalogDownload,
         _ owner: NativeAuthorityOwner, _ files: SavedFiles, subtitles: [CatalogSavedSubtitle] = []) {
        self.subtitles = subtitles
        self.login = login
        self.step = step
        self.item = item
        self.owner = owner
        self.files = files
    }
    var current: Bool {
        owner.permitsSavedMedia(login) && files.storage.valid(key: key, permit: item.permit)
    }
    var probe: CatalogChunk { CatalogChunk(bytes: Data(), length: Int64(item.byteLen), type: item.mediaType) }
    func chunk(first: Int64, last: Int64) async throws -> CatalogChunk {
        guard current else { throw NativeRequestError.stale }
        let data = try await files.read(key, item.permit, first, last)
        guard current, data.count == Int(last - first + 1) else { throw NativeRequestError.stale }
        return CatalogChunk(bytes: data, length: Int64(item.byteLen), type: item.mediaType)
    }
    func record(source: UInt64, played: UInt64, finished: Bool, settle: Bool) async throws {
        guard current else { throw NativeRequestError.stale }
        try await files.save(step, item.permit, source, played, finished, settle)
    }
}

@MainActor @Observable
final class DeviceDownloads {
    private(set) var rows: [CatalogDownloadEntry] = []
    private(set) var lists: [CatalogLocalList] = []
    private(set) var limitsGib: [UInt16] = []
    private(set) var reservedMib: UInt64 = 0
    private(set) var limitGib: UInt64 = 16
    private(set) var list: String?
    private(set) var more = false
    private(set) var page = 0
    private(set) var notice: String?
    private(set) var percent: Int?
    private(set) var transferring = false
    var presenting = false
    var expanded = false
    private(set) var player: CatalogPlayer?
    private(set) var selected: SavedSource?
    private(set) var switching = false
    private var queue: [CatalogLocalStep] = []
    private var index = 0
    private var login: SessionVault.SavedLogin?
    private weak var owner: NativeAuthorityOwner?
    @ObservationIgnored private weak var client: LiveClientData?
    @ObservationIgnored private var files: SavedFiles?
    @ObservationIgnored private var transfer: Task<Void, Never>?
    @ObservationIgnored private var sync: Task<Void, Never>?
    @ObservationIgnored private var stamp = UUID()
    @ObservationIgnored private var loading: (UUID, Task<SavedFiles, Error>)?

    var visible: Bool { !rows.isEmpty || !limitsGib.isEmpty || transferring || notice != nil }
    var online: Bool { client?.featureSession != nil }
    var canPrevious: Bool { index > 0 && !switching }
    var canNext: Bool { index + 1 < queue.count && !switching }

    func close(erase: Bool) {
        stamp = UUID()
        transfer?.cancel()
        sync?.cancel()
        transfer = nil
        sync = nil
        transferring = false
        percent = nil
        notice = nil
        presenting = false
        closePlayer(sync: false)
        let old = files
        files = nil
        let opening = loading?.1
        loading = nil
        login = nil
        owner = nil
        rows = []
        lists = []
        limitsGib = []
        reservedMib = 0
        limitGib = 16
        list = nil
        page = 0
        more = false
        if erase {
            Task {
                if let old { try? await old.erase() }
                else if let opening { try? await opening.value.erase() }
            }
        }
    }

    private func load(_ owner: NativeAuthorityOwner, create: Bool) async throws -> SavedFiles? {
        let visit = stamp
        guard let key = try await owner.savedLogin(create: create) else { return nil }
        guard visit == stamp, owner.permitsSavedMedia(key) else { throw NativeRequestError.stale }
        if let login, login.id != key.id { close(erase: true) }
        if let files, login?.id == key.id { return files }
        self.owner = owner
        login = key
        let opening: Task<SavedFiles, Error>
        if let work = loading, work.0 == key.id { opening = work.1 }
        else {
            opening = Task.detached(priority: .utility) { try SavedFiles(login: key) }
            loading = (key.id, opening)
        }
        defer { if loading?.0 == key.id { loading = nil } }
        let ready = try await opening.value
        guard login?.id == key.id, owner.permitsSavedMedia(key) else { throw NativeRequestError.stale }
        files = ready
        return ready
    }

    func follow(_ state: NativeSessionState, _ owner: NativeAuthorityOwner?) async {
        switch state {
        case .signedOut, .expired, .noServer:
            close(erase: true)
            return
        case .authenticating: close(erase: false); return
        default: break
        }
        guard let owner else { return }
        if let login, !owner.permitsSavedMedia(login) {
            close(erase: state.identity != nil)
            return
        }
        if state.identity == nil, let ready = try? await load(owner, create: false) {
            await refresh(ready, page)
        }
    }

    func connected(_ client: LiveClientData) {
        self.client = client
        guard let owner = client.writeOwner, let session = client.featureSession else { return }
        sync?.cancel()
        sync = Task { [weak self] in
            guard let self, let ready = try? await self.load(owner, create: false), !Task.isCancelled else { return }
            do {
                let connection = try CatalogConnection(data: client, session: session)
                let directory = try await self.reconcile(connection, ready)
                await self.refresh(ready, self.page)
                var deferred = false
                var positionsChanged = false
                while let report = try await ready.pending() {
                    try Task.checkCancellation()
                    guard self.files === ready else { return }
                    let request = try directory.synchronize(current: connection.grant, sample: report)
                    do {
                        let answer = try await connection.send(request)
                        try Task.checkCancellation()
                        try connection.data.requireCurrent(connection.session)
                        guard self.files === ready else { return }
                        guard case .synced(let receipt) = answer.value else { throw NativeRequestError.undecodable }
                        try await ready.acknowledge(receipt)
                        if report.writePosition && receipt.revision == nil { positionsChanged = true }
                    } catch NativeRequestError.http(let status) {
                        try Task.checkCancellation()
                        try connection.data.requireCurrent(connection.session)
                        guard self.files === ready else { return }
                        guard let code = UInt16(exactly: status) else { throw NativeRequestError.undecodable }
                        try await ready.deferUnavailable(report.operationId, code)
                        deferred = true
                    }
                }
                if positionsChanged, self.files === ready, !Task.isCancelled {
                    await self.refresh(ready, self.page)
                }
                if deferred, self.files === ready, !Task.isCancelled {
                    self.notice = "Some plays are waiting for unavailable media. Reconnect to retry."
                }
            } catch {
                guard self.files === ready, !Task.isCancelled else { return }
                self.notice = "Could not sync downloads. Reconnect to retry."
            }
        }
    }

    private func reconcile(_ connection: CatalogConnection, _ files: SavedFiles) async throws -> CatalogSessionHandle {
        let answer = try await connection.send(CatalogRequestHandle.directory(grant: connection.grant))
        guard case .directory(let directory) = answer.value else { throw NativeRequestError.undecodable }
        let folders = try directory.libraries(current: connection.grant)
        let controls = try directory.controls(current: connection.grant)
        let enabled = folders.filter {
            $0.enabled && !$0.isPrivate &&
                ($0.family == "music" || $0.family == "mixed_video" || (controls.profileDownloads && controls.animeProfiles.contains($0.id)))
        }.map(\.id)
        try await files.refresh(connection.grant, enabled, controls.offlineDays)
        try connection.data.requireCurrent(connection.session)
        return directory
    }

    private func refresh(_ ready: SavedFiles, _ target: Int) async {
        let selectedList = list
        guard let result = try? await ready.page(target, selectedList), ready === files, list == selectedList,
              let login, owner?.permitsSavedMedia(login) == true else { return }
        if result.rows.isEmpty && target > 0 { await refresh(ready, 0); return }
        lists = result.lists
        limitsGib = result.limitsGib
        reservedMib = (result.reservedBytes + 1_048_575) >> 20
        limitGib = result.limitBytes >> 30
        list = result.selected
        rows = Array(result.rows.prefix(50))
        more = result.rows.count > 50
        page = target
    }

    func showList(_ id: String?) {
        list = id
        showPage(0)
    }

    func changeLimit(_ gib: UInt16) {
        guard let files, !transferring, player == nil, limitsGib.contains(gib) else { return }
        Task {
            do {
                try await files.setLimit(gib)
                guard self.files === files else { return }
                notice = nil
                await refresh(files, page)
            } catch {
                if self.files === files { notice = "Could not change the download limit. Check the space reserved for saved items." }
            }
        }
    }

    func removeList(_ id: String) {
        guard let files, !transferring, player == nil else { return }
        Task {
            do {
                try await files.removeList(id)
                if self.files === files { showList(nil) }
            } catch { if self.files === files { notice = "Could not remove list." } }
        }
    }

    func showPage(_ target: Int) {
        guard let files, (0..<656).contains(target) else { return }
        Task { await refresh(files, target) }
    }

    func remove(_ row: CatalogDownloadEntry) {
        guard let files, !transferring, player == nil else { return }
        Task {
            do {
                try await files.remove(row.key)
                if self.files === files { notice = nil }
                await refresh(files, page)
            } catch { if self.files === files { notice = "Could not remove download." } }
        }
    }

    func cancel() { transfer?.cancel() }
    func renew(_ row: CatalogDownloadEntry) {
        guard let client, let session = client.featureSession,
              let connection = try? CatalogConnection(data: client, session: session) else { return }
        start(connection, title: row.title, kbps: row.audioKbps, album: false)
    }

    func start(_ connection: CatalogConnection, title: CatalogTitle?, kbps: UInt16?, album: Bool,
               playlist: CatalogPlaylist? = nil) {
        guard !transferring, let owner = connection.data.writeOwner else { return }
        let visit = stamp
        transferring = true
        percent = 0
        notice = "Preparing download…"
        transfer = Task {
            defer {
                if self.stamp == visit {
                    self.transferring = false
                    self.percent = nil
                    self.transfer = nil
                }
            }
            do {
                guard let ready = try await self.load(owner, create: true) else { throw NativeRequestError.stale }
                let directory = try await self.reconcile(connection, ready)
                if album || playlist != nil {
                    var keys = [String]()
                    var saved = [String: String]()
                    var request: CatalogRequestHandle?
                    if let playlist {
                        request = try directory.playlists(library: playlist.library, action: .read(list: playlist))
                    } else if let title {
                        request = try directory.children(parent: title.target, scheme: "album")
                    } else { throw NativeRequestError.undecodable }
                    while let next = request {
                        let answer = try await connection.send(next)
                        let tracks: [CatalogTitle]
                        switch answer.value {
                        case .playlists(let page) where playlist != nil: tracks = page.entries.map(\.title)
                        case .children(let children) where album: tracks = children.page?.titles ?? []
                        default: throw NativeRequestError.undecodable
                        }
                        guard !tracks.isEmpty else { throw NativeRequestError.undecodable }
                        for track in tracks {
                            try Task.checkCancellation()
                            guard keys.count < 32_768 else { throw NativeRequestError.undecodable }
                            if let key = saved[track.target.item] { keys.append(key) }
                            else {
                                let key = try await self.store(track, kbps, connection, directory, ready)
                                saved[track.target.item] = key
                                keys.append(key)
                            }
                        }
                        request = answer.next
                    }
                    try Task.checkCancellation()
                    try connection.data.requireCurrent(connection.session)
                    if let playlist, self.files === ready { try await ready.saveList(playlist, keys) }
                } else if let title { _ = try await self.store(title, kbps, connection, directory, ready) }
                else { throw NativeRequestError.undecodable }
                if self.files === ready { self.notice = "Saved to this device." }
            } catch {
                if self.stamp == visit {
                    self.notice = Task.isCancelled ? "Paused. Continue from Downloads." :
                        "Download interrupted. Check access, free space and the download limit."
                }
            }
            if self.stamp == visit, let files = self.files { await self.refresh(files, self.page) }
        }
    }

    private func store(_ title: CatalogTitle, _ kbps: UInt16?, _ connection: CatalogConnection,
                       _ directory: CatalogSessionHandle, _ ready: SavedFiles) async throws -> String {
        try Task.checkCancellation()
        let answer = try await connection.send(directory.detail(target: title.target))
        guard case .detail(let detail) = answer.value else { throw NativeRequestError.undecodable }
        let opened = try await connection.send(directory.forDownload(detail: detail))
        guard case .opened(let original) = opened.value else { throw NativeRequestError.undecodable }
        let grant = connection.grant
        let rate = title.kind == "music.recording" && detail.media?.video == false ? kbps : nil
        let plan = try rate.map { try original.listeningAt(current: grant, kbps: $0) } ?? original
        let playback = try plan.playback(current: grant)
        if playback.audioKbps != nil {
            _ = try await connection.chunk(plan, part: playback.part, first: 0, last: 0)
        }
        let request = try directory.download(current: grant, plan: plan, detail: detail,
                                             installation: ready.storage.installation(),
                                             nowMs: Int64(Date().timeIntervalSince1970 * 1000))
        let result = try await connection.send(request)
        guard case .download(let manifest) = result.value else { throw NativeRequestError.undecodable }
        let cover = try? await connection.cover(detail.summary, directory: directory)
        try connection.data.requireCurrent(connection.session)
        try Task.checkCancellation()
        guard files === ready else { throw NativeRequestError.stale }
        var tracks: [CatalogSavedSubtitle] = []
        if playback.video, let list = try? await connection.subtitleFiles(plan, part: playback.part) {
            var remaining = 12 * 1024 * 1024
            for file in list {
                try Task.checkCancellation()
                guard files === ready else { throw NativeRequestError.stale }
                guard let bytes = try? await connection.subtitleBytes(plan, part: playback.part, file: file),
                      bytes.count <= remaining, let contents = String(data: bytes, encoding: .utf8) else { continue }
                remaining -= bytes.count
                tracks.append(CatalogSavedSubtitle(id: file.id, format: file.format, language: file.language,
                    title: file.title, preferred: file.preferred == true, forced: file.forced == true,
                    commentary: file.commentary == true, sdh: file.hearingImpaired == true, contents: contents))
            }
        }
        try Task.checkCancellation()
        try connection.data.requireCurrent(connection.session)
        guard files === ready else { throw NativeRequestError.stale }
        let row = try await ready.start(manifest, cover, tracks)
        await refresh(ready, page)
        var offset = row.received
        let block = UInt64(ready.storage.blockSize())
        while offset < row.byteLen {
            try Task.checkCancellation()
            guard files === ready else { throw NativeRequestError.stale }
            notice = title.title
            percent = Int(offset * 100 / row.byteLen)
            let last = min(row.byteLen, offset + block) - 1
            let chunk = try await connection.chunk(plan, part: playback.part, first: Int64(offset), last: Int64(last))
            try Task.checkCancellation()
            guard chunk.length == Int64(row.byteLen), chunk.type == manifest.mediaType,
                  chunk.bytes.count == Int(last - offset + 1), files === ready else { throw NativeRequestError.stale }
            offset = try await ready.append(row.key, manifest.permit, offset, chunk.bytes)
        }
        return row.key
    }

    func play(_ row: CatalogDownloadEntry, index: Int) {
        guard let files, !switching else { return }
        let at = page * 50 + index
        let id = list
        Task {
            guard let order = try? await files.order(id, at, row.key),
                  self.files === files, id == self.list, !switching else { return }
            advance(order.steps, Int(order.index))
        }
    }

    func change(_ previous: Bool) {
        guard !switching, player != nil else { return }
        let next = previous ? index - 1 : index + 1
        if queue.indices.contains(next) { advance(queue, next) }
    }

    private func advance(_ order: [CatalogLocalStep], _ slot: Int) {
        guard let files, let owner, let login, owner.permitsSavedMedia(login), !switching else { return }
        switching = true
        let visit = stamp
        Task {
            defer { if visit == self.stamp { self.switching = false } }
            if let old = self.player {
                guard await old.finish(), self.player === old else { return }
                old.stop()
                self.player = nil
                self.selected = nil
            }
            do {
                let item = try await files.item(order[slot])
                let tracks = try await files.subtitles(order[slot].key, item.permit)
                let source = SavedSource(login, order[slot], item, owner, files, subtitles: tracks)
                guard visit == self.stamp, source.current, self.files === files else { return }
                let player = try CatalogPlayer(saved: source)
                self.player = player
                self.selected = source
                self.queue = order
                self.index = slot
                self.expanded = true
                self.presenting = true
                self.notice = nil
                if !item.playback.video {
                    player.artwork = { [weak source] in
                        guard let source, source.current else { return nil }
                        return try? await source.files.cover(source.key)
                    }
                    player.startListening(title: item.title.title, artist: item.media?.artists.first,
                        step: { [weak self] previous in self?.change(previous) },
                        upcoming: { nil }, completed: { [weak self, weak player] in
                            guard let self, let player, player === self.player else { return }
                            if self.canNext { self.change(false) }
                            else { self.finish() }
                        }, revoke: { [weak self, weak player] in
                            if let self, let player, player === self.player { self.closePlayer() }
                        })
                }
            } catch {
                if self.stamp == visit {
                    self.notice = "Download unavailable. Renew or remove the copy."
                    self.expanded = false
                }
            }
        }
    }

    func finish() {
        guard let player, !switching else { return }
        Task {
            if await player.finish(), self.player === player { self.closePlayer() }
        }
    }

    func closePlayer(sync: Bool = true) {
        player?.stop()
        player = nil
        selected = nil
        expanded = false
        switching = false
        queue = []
        if sync, let files {
            Task { await refresh(files, page) }
            if let client { connected(client) }
        }
    }
}
