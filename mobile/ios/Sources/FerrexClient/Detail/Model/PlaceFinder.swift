import Foundation
import FerrexFoundation
import FerrexDesign
import ImageIO
import Observation
import UIKit

private actor PreviewDecoder {
    /// Check dimensions before decoding. Keep stills out of the artwork
    /// cache and refuse images larger than this route's small preview.
    func decode(_ jpeg: Data) throws -> FerrexDecodedImage {
        try Task.checkCancellation()
        guard let source = CGImageSourceCreateWithData(jpeg as CFData, nil), CGImageSourceGetCount(source) == 1,
              CGImageSourceGetType(source).map({ $0 as String }) == "public.jpeg",
              CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue,
              (1...960).contains(width), (1...540).contains(height),
              let image = CGImageSourceCreateImageAtIndex(source, 0,
                  [kCGImageSourceShouldCacheImmediately: true] as CFDictionary) else { throw NativeRequestError.undecodable }
        return FerrexDecodedImage(cgImage: image)
    }
}

/// One silent visit. Decode before the next tap and keep only a few
/// recent steps, all in memory. Never use the artwork or disk cache.
@MainActor
@Observable
final class PlaceFinder: Identifiable {
    typealias Cursor = PlaceSearch.Cursor

    struct Frame: Sendable {
        let cursor: Cursor
        let places: StoryPlaces
        let pixels: FerrexDecodedImage
        func at(_ cursor: Cursor) -> Frame {
            Frame(cursor: cursor, places: places, pixels: pixels)
        }

        var mark: StoryPlaces.Mark { places.marks[cursor.mark] }
        var point: StoryPlace { places.point(mark.start_ms) }

        func matches(_ other: Cursor) -> Bool {
            cursor.entry == other.entry && cursor.mark == other.mark
        }
    }

    struct Selection: Equatable {
        let entry: Int
        let position: UInt64
    }

    let search: PlaceSearch
    let shown: DetailShownActions
    private let access: PlaceAccess
    private let active: @MainActor () -> Bool
    private(set) var frame: Frame?
    private(set) var picture: UIImage?
    private(set) var revealing = false
    private(set) var loading = false
    private(set) var scanning = false
    private(set) var committing = false
    private(set) var confirmed: Selection?
    private(set) var notice: String?
    private(set) var needsRefresh = false
    private(set) var backedUp = false
    private(set) var fromAnchor = false
    private var retry: Cursor?
    private var closed = false

    private let decoder = PreviewDecoder()
    @ObservationIgnored private var prepared: [Frame] = []
    @ObservationIgnored private var warming: Task<Void, Never>?
    @ObservationIgnored private var read: Task<Frame, Error>?
    @ObservationIgnored private var prefetch: (Cursor, Task<Frame, Error>)?
    @ObservationIgnored private var transition: Task<Void, Never>?
    @ObservationIgnored private var anchorTimeout: Task<Void, Never>?
    @ObservationIgnored private var advance: Task<Void, Never>?
    @ObservationIgnored private var ticket = UUID()

    init(search: PlaceSearch, shown: DetailShownActions, access: PlaceAccess, active: @escaping @MainActor () -> Bool) {
        self.search = search
        self.shown = shown
        self.access = access
        self.active = active
    }

    var current: Bool {
        !closed && active() && (try? access.connection.requireCurrent()) != nil
    }

    var canRetry: Bool { retry != nil }

    var originalPlace: PlaceReturn? {
        let entry = search.entries[search.focus]
        guard let limit = entry.limit, let revision = access.source.file_revision else { return nil }
        return PlaceReturn(target: entry.target, revision: revision, positionMS: limit)
    }

    var next: Cursor? {
        guard let frame else { return nil }
        return search.next(frame.cursor, count: frame.places.marks.count)
    }

    var resumeEpisode: String? {
        guard let cursor = frame?.cursor, cursor.pass != .confirm, cursor.entry != search.focus,
              search.entries[search.focus].limit != nil else { return nil }
        return search.entries[search.focus].number
    }

    func browseResumeEpisode() {
        guard resumeEpisode != nil, !loading, !scanning, !committing, notice == nil else { return }
        show(Cursor(pass: .moments, entry: search.focus))
    }

    var nextEpisode: Bool {
        guard let frame, frame.cursor.pass == .moments, next == nil else { return false }
        return search.entries.indices.contains(frame.cursor.entry + 1)
    }

    /// The optional anchor is a hint. It has to name an episode from this
    /// exact title, still in the same edition, and precede the resume point.
    func open() {
        guard frame == nil, !loading, !needsRefresh, current else { return }
        guard access.source.enabled, search.initial.pass == .moments else { show(search.initial); return }
        let token = ticket
        loading = true
        // A slow optional hint must not delay an ordinary visit. Once a
        // picture is visible, even a late hint cannot move the viewer.
        anchorTimeout = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .milliseconds(750)) } catch { return }
            guard let self, self.ticket == token, self.current else { return }
            self.show(self.search.initial)
        }
        transition = Task { @MainActor [weak self, access, search] in
            let anchor = try? await access.connection.anchor(access.source)
            guard let self, !Task.isCancelled, token == self.ticket, self.current else { return }
            let start = search.start(at: anchor)
            self.show(start, anchor: anchor?.file_id == search.entries[start.entry].file ? anchor : nil)
        }
    }

    /// Start the first reads on entry, but keep even a prepared picture
    /// behind the explanation until the viewer chooses to reveal it.
    func reveal() {
        if current, !needsRefresh, notice == nil { revealing = true }
    }

    private func fetch(_ cursor: Cursor, anchor: StoryPlace? = nil) -> Task<Frame, Error> {
        let entry = search.entries[cursor.entry]
        let known = prepared.last { $0.cursor.entry == cursor.entry }?.places
        return Task { @MainActor [access, decoder] in
            try Task.checkCancellation()
            let places: StoryPlaces
            if let known { places = known }
            else { places = try await access.connection.places(entry.file, through: entry.limit) }
            if places.file_id == access.source.file_id, places.file_revision != access.source.file_revision {
                throw NativeRequestError.stale
            }
            var target = cursor
            if let anchor, anchor.file_id == entry.file, anchor.file_revision == places.file_revision,
               anchor.position_ms < (entry.limit ?? places.duration_ms), anchor.position_ms < places.duration_ms {
                target.mark = places.marks.lastIndex { $0.still_ms <= anchor.position_ms } ?? 0
            }
            guard places.marks.indices.contains(target.mark) else { throw NativeRequestError.invalidPath }
            let point = places.point(places.marks[target.mark].still_ms)
            try Task.checkCancellation()
            let jpeg = try await access.connection.still(point)
            let pixels = try await decoder.decode(jpeg)
            try Task.checkCancellation()
            return Frame(cursor: target, places: places, pixels: pixels)
        }
    }

    private func cancelRead() {
        ticket = UUID()
        anchorTimeout?.cancel()
        anchorTimeout = nil
        read?.cancel()
        read = nil
        transition?.cancel()
        transition = nil
        loading = false
    }

    private func show(_ cursor: Cursor, anchor: StoryPlace? = nil, back: Bool = false) {
        guard current, search.entries.indices.contains(cursor.entry), !committing, !needsRefresh else { return }
        cancelRead()
        let token = ticket
        notice = nil
        retry = nil
        if anchor == nil, let cached = prepared.last(where: { $0.matches(cursor) }) {
            install(cached.at(cursor), back: back, anchored: false)
            return
        }
        let task: Task<Frame, Error>
        if anchor == nil, let prefetched = prefetch, prefetched.0.entry == cursor.entry,
           prefetched.0.mark == cursor.mark {
            // Promote the request in flight. Its completion must have one owner.
            task = prefetched.1
            warming?.cancel()
            warming = nil
            prefetch = nil
        } else {
            cancelPrefetch()
            task = fetch(cursor, anchor: anchor)
        }
        read = task
        loading = true
        transition = Task { @MainActor [weak self] in
            do {
                let result = try await task.value
                guard let self, !Task.isCancelled, token == self.ticket, self.current else { return }
                if let anchor, (anchor.file_revision != result.places.file_revision ||
                                anchor.position_ms >= result.places.duration_ms) {
                    self.show(self.search.initial)
                    return
                }
                let anchored = anchor != nil && result.cursor.mark != 0
                self.install(anchor == nil ? result.at(cursor) : result, back: back, anchored: anchored)
            } catch {
                guard let self, !Task.isCancelled, token == self.ticket else { return }
                if StoryConnection.needsFreshTitle(error) {
                    self.unavailable()
                    return
                }
                if anchor != nil, cursor != self.search.initial {
                    self.show(self.search.initial)
                    return
                }
                self.failed(cursor)
            }
        }
    }

    private func install(_ update: Frame, back: Bool, anchored: Bool) {
        remember(update)
        picture = UIImage(cgImage: update.pixels.cgImage)
        frame = update
        loading = false
        read = nil
        backedUp = back
        fromAnchor = anchored
        // At the last picture leave both decisions on screen. Replacing
        // the stop button while a finger is coming down can lose a tap.
        if scanning, next != nil { schedule() }
        prepareNext()
    }

    private func remember(_ update: Frame) {
        prepared.removeAll { $0.matches(update.cursor) }
        prepared.append(update)
        if prepared.count > 7 { prepared.removeFirst() }
    }

    func ready(_ cursor: Cursor) -> Bool {
        prepared.contains { $0.matches(cursor) }
    }

    private func cancelPrefetch() {
        warming?.cancel()
        warming = nil
        prefetch?.1.cancel()
        prefetch = nil
    }

    /// A serial look-ahead. Skip pictures already decoded, including
    /// the same opening when switching from episodes to moments.
    private func prepareNext() {
        guard let frame, !loading, current, notice == nil else { return }
        for to in search.nearby(frame.cursor, count: frame.places.marks.count) where !ready(to) {
            if prefetch?.0 == to { return }
            cancelPrefetch()
            let request = fetch(to)
            prefetch = (to, request)
            warming = Task { @MainActor [weak self] in
                let reply = await request.result
                guard let self, !Task.isCancelled, self.prefetch?.0 == to else { return }
                self.prefetch = nil
                self.warming = nil
                guard self.current else { self.unavailable(); return }
                switch reply {
                case .success(let image):
                    self.remember(image)
                    self.prepareNext()
                case .failure(let error):
                    // A transient miss can be retried on demand. A revoked
                    // grant or a replaced file retires all the old pictures.
                    if StoryConnection.needsFreshTitle(error) { self.unavailable() }
                }
            }
            return
        }
        cancelPrefetch()
    }

    private func failed(_ cursor: Cursor) {
        loading = false
        read = nil
        stopScanning()
        retry = cursor
        notice = frame == nil ? "Couldn’t load this preview. You can retry or return to the title."
            : "Couldn’t load the next picture. You’re still looking at the last preview."
    }

    private func unavailable() {
        stopScanning()
        cancelRead()
        clearPictures()
        retry = nil
        committing = false
        needsRefresh = true
        notice = "This video changed or is no longer available. Reload the title to check what you can play."
    }

    func tryAgain() {
        guard !committing, !loading, let retry else { return }
        show(retry)
    }

    func step() {
        guard !loading, !committing, let frame else { return }
        stopScanning()
        if let next { show(next) }
        else if nextEpisode { show(Cursor(pass: .moments, entry: frame.cursor.entry + 1)) }
    }

    /// A drag only requests its final mark. Neither the slider nor its
    /// accessibility adjustment can seek or cross the saved boundary.
    func jump(to index: Int) {
        guard let frame, !loading, !scanning, !committing, notice == nil else { return }
        var cursor = frame.cursor
        switch cursor.pass {
        case .episodes where search.entries.indices.contains(index): cursor.entry = index
        case .moments where frame.places.marks.indices.contains(index): cursor.mark = index
        default: return
        }
        if cursor != frame.cursor { show(cursor) }
    }

    func browseEpisodes() {
        guard let cursor = frame?.cursor, cursor.pass == .moments, search.entries.count > 1,
              !loading, !scanning, !committing else { return }
        show(Cursor(pass: .episodes, entry: cursor.entry))
    }

    func startScanning(immediate: Bool = false) {
        guard current, !scanning, !loading, !committing, notice == nil, let next else { return }
        scanning = true
        if immediate { show(next) }
        else { schedule() }
    }

    /// The delay begins only once the new image is visible. A slow fetch
    /// cannot skip several pictures or race ahead across an episode change.
    private func schedule() {
        advance?.cancel()
        advance = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .milliseconds(1_000)) } catch { return }
            guard let self, !Task.isCancelled, self.scanning, self.current, let next = self.next else { return }
            self.show(next)
        }
    }

    func stopScanning() {
        if scanning, loading { cancelRead() }
        scanning = false
        advance?.cancel()
        advance = nil
    }

    func unfamiliar() {
        guard let frame, frame.cursor.pass != .confirm, !committing, scanning || !loading else { return }
        stopScanning()
        let target = search.unfamiliar(frame.cursor)
        show(target, back: target.entry != frame.cursor.entry || target.mark != frame.cursor.mark)
    }

    func select() {
        guard let cursor = frame?.cursor, !committing, !loading, !canRetry else { return }
        stopScanning()
        switch cursor.pass {
        case .episodes: show(Cursor(pass: .moments, entry: cursor.entry))
        case .moments: show(Cursor(pass: .confirm, entry: cursor.entry, mark: cursor.mark))
        case .confirm: break // A repeated choice can never commit.
        }
    }

    func earlier() {
        guard let cursor = frame?.cursor, let target = search.earlier(cursor), !loading, !committing else { return }
        stopScanning()
        show(target)
    }

    func adjacentSeason(forward: Bool) -> Cursor? {
        guard let cursor = frame?.cursor, !scanning, !committing, !loading, !needsRefresh else { return nil }
        return search.adjacentSeason(cursor, forward: forward)
    }

    func jumpSeason(forward: Bool) {
        guard let target = adjacentSeason(forward: forward) else { return }
        show(target)
    }

    func restart(episodes: Bool = false) {
        guard !committing else { return }
        stopScanning()
        if episodes { show(Cursor(pass: .episodes, entry: 0)) }
        else { show(Cursor(pass: .moments, entry: frame?.cursor.entry ?? search.initial.entry)) }
    }

    func explore() {
        guard let cursor = frame?.cursor, cursor.pass == .confirm, !committing else { return }
        show(Cursor(pass: .moments, entry: cursor.entry, mark: cursor.mark))
    }

    /// No cursor movement grants playback or tells Story about a missed
    /// stretch. Only the final Play verifies and commits the chosen point.
    func play() {
        guard revealing, let frame, frame.cursor.pass == .confirm, !loading, !canRetry,
              !committing, confirmed == nil, current else { return }
        notice = nil
        retry = nil
        let token = ticket
        committing = true
        transition = Task { @MainActor [weak self, access] in
            do {
                try await access.connection.recover(frame.point)
                guard let self, !Task.isCancelled, self.ticket == token, self.current else { return }
                self.confirmed = Selection(entry: frame.cursor.entry, position: frame.mark.start_ms)
            } catch {
                guard let self, !Task.isCancelled, self.ticket == token else { return }
                if StoryConnection.needsFreshTitle(error) {
                    self.unavailable()
                    return
                }
                self.committing = false
                self.notice = "Couldn’t verify this starting point. Try Play again or return to the title."
            }
        }
    }

    func close() {
        closed = true
        revealing = false
        stopScanning()
        cancelRead()
        clearPictures()
    }

    private func clearPictures() {
        cancelPrefetch()
        frame = nil
        picture = nil
        prepared.removeAll()
    }
}
