@preconcurrency import AVFoundation
import Foundation
import Observation
import FerrexFoundation

@MainActor
protocol StoryOwner: AnyObject {
    func pausedStory(file: UUID) -> (attempt: UUID, positionMS: UInt64, captions: String?, audio: String?)?
    func holdForStory(file: UUID) -> (token: UUID, positionMS: UInt64)?
    func ownsStoryHold(_ token: UUID) -> Bool
    func storyLanguages(_ token: UUID) -> (captions: String?, audio: String?)
    func activateStoryAudio(_ token: UUID) -> Bool
    func endStoryHold(_ token: UUID, resume: Bool)
}

extension NativeAuthorityOwner: StoryOwner {}

/// A single replay can span several decoders. Count only uninterrupted
/// playback toward dismissal, keeping a hidden overlay hidden on handoff.
@MainActor
@Observable
final class StoryReplayOverlay {
    private var visible = true
    @ObservationIgnored private var hideAt: ContinuousClock.Instant?

    func shown(paused: Bool, assisted: Bool) -> Bool {
        visible || paused || assisted
    }

    func show() {
        visible = true
        hideAt = nil
    }

    func update(playing: Bool, at now: ContinuousClock.Instant) {
        guard playing else { hideAt = nil; return }
        guard visible else { return }
        if let hideAt {
            if now >= hideAt { visible = false }
        } else {
            hideAt = now + .seconds(3)
        }
    }
}

/// The film remains installed and paused for the entire detour. This private
/// decoder has neither a progress writer nor a Now Playing registration.
@MainActor
@Observable
final class StoryController {
    private(set) var source: StorySource?
    private(set) var sourceUnavailable = false
    private(set) var eraseReceipt: UUID?
    private(set) var room: StoryRoom?
    private(set) var showing = false
    private(set) var busy = false
    private(set) var unverified = false
    private(set) var notice: String?
    private(set) var suggestion: StoryPauseCard?
    private(set) var context: StoryContext?
    private(set) var loadingContext = false
    private(set) var contextFailed = false
    private(set) var reportFailed = false
    private(set) var includeEarlier = false
    private(set) var confirmation: StoryConfirmation?
    private(set) var exchangeReady = false
    private(set) var exchange: Range<UInt64>?
    private(set) var exchangeRetry = false
    @ObservationIgnored private var exchangeClock = StoryExchangeClock()
    @ObservationIgnored private var exchangeDeadline: ContinuousClock.Instant?
    @ObservationIgnored private var seekAnchor: (target: UInt64, expires: ContinuousClock.Instant)?
    @ObservationIgnored private var anchorWrite: Task<Void, Never>?
    var offersExchange: Bool {
        available && room == nil && !unverified && source?.tools == true && draft.marking == nil
    }
    private let preferences: (any FerrexPreferenceStore)?
    private var locallyHidden = false
    @ObservationIgnored private var lookup: Task<Void, Never>?
    @ObservationIgnored private var lookupID: UUID?
    @ObservationIgnored private var pausePoint: StoryPausePoint?
    @ObservationIgnored private var dismissedPause: StoryPausePoint?
    @ObservationIgnored private var invited = false
    @ObservationIgnored private var offered = false
    @ObservationIgnored private var canRememberReplay = false
    private(set) var engine: AVPlayer?
    private(set) var replayOverlay: StoryReplayOverlay?
    private(set) var paused = false
    private(set) var captionsEnabled: Bool?
    private(set) var remaining = 0
    private(set) var origin: StoryMoment?
    // The film resumes between requests. Apply an offset only to the point
    // and languages that produced that thread, never to a later film clock.
    private var thread: (offset: UInt32, position: UInt64, captions: String?, audio: String?, text: String)?
    private(set) var threads: [String] = []
    var more: UInt32? { thread?.offset }
    private var lastReplay: StoryLastReplay?
    var canAddLastReplay: Bool {
        guard !unverified, canManage, lastReplay?.usable(for: source) == true, let connection else { return false }
        return (try? connection.requireCurrent()) != nil
    }
    private(set) var edits: [StorySavedEdit]?
    private(set) var scenePicker: StoryScenePicker?
    private(set) var cuts: [StorySavedEdit]?
    private(set) var editTitle: String?
    private(set) var composing = false
    private(set) var review: StoryImport?
    private(set) var otherCut: StoryManifest?
    private(set) var adjustments = [StoryAdjustment]()
    private(set) var reviewIndex = 0
    private(set) var exportBytes: Data?
    var draft = StoryDraft()
    var importName = ""
    var query = "" {
        didSet { if oldValue != query { thread = nil } }
    }
    var canManage: Bool { room == nil && connection?.canManage == true && source?.can_manage == true }
    var available: Bool {
        guard let source, permitted() else { return false }
        guard let room else { return true }
        return source.enabled && room.ready && partyTime(room) != nil
    }
    // Document pickers can outlive the presentation that opened them.
    var panelID: UUID? { token }
    var participating: Bool { together != nil }
    @ObservationIgnored var permitted: @MainActor () -> Bool = { true }
    @ObservationIgnored var partyTime: @MainActor (StoryRoom) -> UInt64? = { _ in nil }
    @ObservationIgnored private weak var owner: (any StoryOwner)?
    @ObservationIgnored private var file: UUID?
    // A missing revision in an existing binding means the server rejected
    // this decoder. Only retiring the playback releases that restriction.
    @ObservationIgnored private var binding: (file: UUID, revision: String?, fileRevision: String?)?
    @ObservationIgnored private var connection: StoryConnection?
    @ObservationIgnored private var loading: Task<Void, Never>?
    @ObservationIgnored private var action: Task<Void, Never>?
    @ObservationIgnored private var monitor: Task<Void, Never>?
    @ObservationIgnored private var probe: Task<Void, Never>?
    @ObservationIgnored private var captionLoad: Task<Void, Never>?
    @ObservationIgnored private var captionGroup: AVMediaSelectionGroup?
    @ObservationIgnored private var captionChoice: Bool?
    @ObservationIgnored private var token: UUID?
    @ObservationIgnored private var pendingRecap: UUID?
    @ObservationIgnored private var position: UInt64 = 0
    @ObservationIgnored private var evidence = StoryEvidence()
    @ObservationIgnored private var reports: StoryReports?
    @ObservationIgnored private var editClock: StoryEditClock?
    @ObservationIgnored private var together: StoryTogether?
    @ObservationIgnored private var loader: CatalogResourceLoader?
    @ObservationIgnored private var personalReel: StoryReel?
    @ObservationIgnored private var replayExpiry: Task<Void, Never>?
    @ObservationIgnored private var lastVerified = ContinuousClock.now
    @ObservationIgnored private var motionAt = ContinuousClock.now
    @ObservationIgnored private var lastTime = 0.0
    @ObservationIgnored private var duration = 0.0

    init(owner: (any StoryOwner)?, preferences: (any FerrexPreferenceStore)? = nil) {
        self.owner = owner
        self.preferences = preferences
    }

    func follow(file: UUID, connection: StoryConnection, room: StoryRoom? = nil) {
        if let room, room.file != file { suspend(); return }
        if let binding, binding.file == file, binding.revision == nil { return }
        if self.file == file, let previous = self.connection, (try? previous.requireCurrent()) != nil {
            if self.room != room {
                // A changed roster, pause, occurrence or route retires the
                // old vote. Never infer coverage across a party command.
                reports?.enqueue(evidence.interrupt())
                leave(resume: false)
                clearExchangeClock()
                forgetLastReplay()
                clearEditor()
                query = ""
                thread = nil
                clearVisit()
                self.room = room
            }
            return
        }
        suspend()
        self.room = room
        guard owner != nil, permitted() else { self.room = nil; return }
        self.file = file
        self.connection = connection
        loading = Task { @MainActor [weak self] in
            // A 404 on an older server leaves the ordinary player unchanged.
            let fetched = try? await connection.source(file)
            guard !Task.isCancelled, let self, self.file == file else { return }
            guard let fetched else { self.sourceUnavailable = true; return }
            self.install(fetched, connection: connection)
        }
    }

    @discardableResult
    private func install(_ value: StorySource, connection: StoryConnection, changedSettings: Bool = false) -> Bool {
        // A playback can keep the original file open after a replacement
        // under the same ID. Never re-label its samples after a refresh.
        if let binding, binding.file == value.file_id {
            let canRotate = changedSettings && source?.enabled != value.enabled &&
                value.file_revision?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            guard binding.revision != nil, binding.fileRevision == value.file_revision,
                  binding.revision == value.revision || canRotate else {
                withdraw(value.file_id)
                return false
            }
        }
        sourceUnavailable = false
        binding = (value.file_id, value.revision, value.file_revision)
        unverified = false
        if source != value || (value.enabled && reports == nil) {
            if source != nil { clearExchangeClock() }
            evidence = StoryEvidence()
            forgetLastReplay()
            clearVisit()
            source = value
            edits = nil
            clearEditor()
            reports = nil
            if value.enabled {
                reports = StoryReports(connection: connection, source: value) { [weak self] reporting in
                    // The same viewer can reopen the same revision while a
                    // final report from the previous login is still pending.
                    guard let self, self.reports === reporting, !self.unverified else { return }
                    self.withdraw(value.file_id)
                }
            }
            query = ""
            thread = nil
        }
        return true
    }

    private func withdraw(_ file: UUID) {
        binding = (file, nil, nil)
        evidence = StoryEvidence()
        reports = nil
        suspend()
    }

    func observe(file: UUID, value: NativeMediaSession.Observation?) {
        guard self.file == file, !unverified else { return }
        let observed = !showing && permitted() ? value : nil
        if room == nil, source?.tools == true {
            exchangeClock.observe(observed)
            if exchangeReady != exchangeClock.ready { exchangeReady = exchangeClock.ready }
            if let seekAnchor, let observed, observed.playing {
                self.seekAnchor = nil
                let at = observed.positionUS / 1_000
                if seekAnchor.expires > .now, max(at, seekAnchor.target) - min(at, seekAnchor.target) < 2_000 {
                    markInteraction()
                }
            }
        }
        if let reports { reports.enqueue(evidence.observe(observed)) }
    }

    func clearExchangeClock() {
        exchangeClock = StoryExchangeClock()
        exchangeReady = false
        seekAnchor = nil
        anchorWrite?.cancel()
        anchorWrite = nil
    }

    func seeking(to seconds: Double, playing: Bool) {
        clearExchangeClock()
        guard playing, offersExchange, source?.enabled == true, (0...604_800).contains(seconds) else { return }
        seekAnchor = (UInt64(seconds * 1_000), .now + .seconds(6))
    }

    /// Only after a deliberate interaction. No timer, pause, stop or
    /// automatic episode transition can advance this suggested starting point.
    func markInteraction() {
        guard !showing, offersExchange, let source, source.enabled, let connection,
              let position = exchangeClock.activePosition else { return }
        anchorWrite?.cancel()
        anchorWrite = Task { @MainActor [weak self] in
            guard let self, self.source == source, self.offersExchange else { return }
            try? await connection.markAnchor(source, at: position)
        }
    }

    func present(shortcut: StoryPauseCard.Choice = .open) {
        guard beginHold(shortcut) else { return }
        // Only opening the history menu counts as seeing its invitation.
        if source?.enabled == false { invited = true }
        refresh(shortcut: shortcut)
    }

    private func beginHold(_ shortcut: StoryPauseCard.Choice) -> Bool {
        guard !showing, available, let connection, (try? connection.requireCurrent()) != nil,
              let source, let point = owner?.holdForStory(file: source.file_id) else { return false }
        reports?.enqueue(evidence.interrupt())
        clearMoment()
        showing = true
        token = point.token
        pendingRecap = shortcut == .recap ? point.token : nil
        position = point.positionMS
        // A backwards seek lowers the spoiler boundary. Never continue an
        // older thread from a point later than this installation's hold.
        if let thread, thread.position > point.positionMS { self.thread = nil }
        notice = nil
        monitor = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(self?.together == nil ? 200 : 50)) } catch { return }
                guard let self, self.token == point.token else { return }
                self.tick(point.token)
            }
        }
        return true
    }

    private func current(_ token: UUID) -> Bool {
        guard self.token == token, showing, permitted(), owner?.ownsStoryHold(token) == true,
              let connection else { return false }
        if let room, !room.ready || partyTime(room) == nil { return false }
        return (try? connection.requireCurrent()) != nil
    }

    func refresh(shortcut: StoryPauseCard.Choice = .open) {
        guard !busy, let token, current(token), let connection, let file else { return }
        clearMoment()
        busy = true
        action = Task { @MainActor [weak self] in
            do {
                let value = try await connection.source(file)
                guard let self, self.current(token) else { return }
                guard self.install(value, connection: connection) else { return }
                if self.room != nil && !value.enabled { self.leave(resume: false); return }
                self.composing = self.draft.marking != nil && value.enabled
                self.notice = nil
                self.busy = false
                if value.enabled, self.room == nil, !self.composing {
                    self.continueStory(token, shortcut: shortcut)
                }
            } catch { self?.uncertain(token) }
        }
    }

    func setEnabled(_ enabled: Bool) {
        guard !busy, !unverified, let token, current(token), let connection, canManage,
              let file, source?.enabled != enabled else { return }
        busy = true
        // Delivery can be unknown after a cancellation. Require a fresh read
        // before collecting any more intervals for this version.
        unverified = true
        clearVisit()
        query = ""
        thread = nil
        forgetLastReplay()
        clearEditor()
        action = Task { @MainActor [weak self, reports] in
            await reports?.drain()
            guard self?.current(token) == true else { return }
            do {
                let value = try await connection.setEnabled(enabled, file: file)
                guard let self, self.current(token) else { return }
                // Our own acknowledged settings write rotates the revision.
                guard self.install(value, connection: connection, changedSettings: true) else { return }
                self.notice = nil
                self.busy = false
                if enabled {
                    if value.pause_context != true { self.notice = "Story will use scenes you play from now on." }
                    self.continueStory(token, shortcut: .open)
                } else {
                    // Acknowledge the deletion only after verifying the new source.
                    self.invited = true
                    self.leave()
                    self.eraseReceipt = UUID()
                }
            } catch { self?.uncertain(token) }
        }
    }

    private func uncertain(_ token: UUID) {
        guard current(token) else { return }
        busy = false
        unverified = true
        notice = "Story status is uncertain. Check again before continuing."
    }

    func listEdits() {
        guard !busy, !unverified, let token, current(token), let connection, canManage,
              let source, source.enabled else { return }
        interruptLookup()
        busy = true
        notice = nil
        action = Task { @MainActor [weak self] in
            do {
                let edits = try await connection.savedEdits(source)
                guard let self, self.current(token) else { return }
                self.clearMoment()
                self.edits = edits
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.notice = "Saved edits are unavailable."
            }
        }
    }

    func hideEdits() {
        guard !busy, engine == nil else { return }
        scenePicker = nil
        edits = nil
        notice = nil
        checkMoment()
    }

    private func clearEditor() {
        scenePicker = nil
        draft = StoryDraft()
        clearReview()
        cuts = nil
        threads = []
        exportBytes = nil
        composing = false
    }

    func compose() {
        guard !busy, canManage, source?.enabled == true else { return }
        if draft.name.isEmpty { draft.name = "Story edit \((edits?.count ?? 0) + 1)" }
        composing = true
        notice = nil
    }

    func closeEditor() {
        guard !busy else { return }
        if cuts != nil { cuts = nil; notice = nil; return }
        composing = false
        clearReview()
        notice = nil
    }

    private func clearReview() {
        review = nil
        otherCut = nil
        adjustments = []
        reviewIndex = 0
        importName = ""
    }

    func startScene() {
        guard composing, !busy, let token, current(token) else { return }
        draft.marking = position
        leave()
    }

    func endScene() {
        guard composing, !busy, let token, current(token) else { return }
        notice = draft.append(endingAt: position) ? "Scene added." : "Choose at least half a second after the start."
    }

    func browseCuts() {
        guard composing, !busy, canManage, draft.marking == nil, draft.scenes.count < 512,
              let token, current(token), let connection, let source, source.enabled else { return }
        busy = true
        notice = "Looking for saved cuts…"
        action = Task { @MainActor [weak self] in
            do {
                let library = try await connection.savedEdits(source, allFiles: true)
                guard let self, self.current(token) else { return }
                let choices = library.filter { $0.duration_ms > 0 }
                self.cuts = choices.isEmpty ? nil : choices
                self.notice = choices.isEmpty ? "Save a cut first, then add its scenes here." : nil
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.notice = "Saved cuts are unavailable."
                self.busy = false
            }
        }
    }

    func addScenes(_ edit: StorySavedEdit) {
        guard cuts?.contains(edit) == true else { return }
        appendScenes(durationMS: edit.duration_ms) { try await $0.scenes(edit) }
    }

    func addLastReplay() {
        guard cuts == nil, canAddLastReplay, let lastReplay else { return }
        appendScenes(durationMS: lastReplay.durationMS, replay: lastReplay) {
            try await $0.replayScenes(lastReplay.id)
        }
    }

    private func appendScenes(durationMS: UInt64, replay: StoryLastReplay? = nil,
                              read: @escaping @MainActor (StoryConnection) async throws -> StoryLocalCut) {
        guard composing, !busy, !unverified, canManage, draft.marking == nil, draft.scenes.count < 512,
              let token, current(token), let connection, let source, source.enabled else { return }
        busy = true
        notice = "Loading scenes…"
        action = Task { @MainActor [weak self] in
            do {
                let cut = try await read(connection)
                guard let self, self.current(token) else { return }
                if let replay {
                    guard self.lastReplay == replay, self.canAddLastReplay,
                          cut.instructions.order?.count == replay.clips else { throw NativeRequestError.stale }
                }
                guard self.draft.append(cut, to: source, durationMS: durationMS) else {
                    throw NativeRequestError.undecodable
                }
                self.cuts = nil
                self.notice = self.draft.includesCurrentFile
                    ? (replay == nil ? "Added scenes in their saved order." : "Added scenes from your last replay.")
                    : "Added scenes. Include a scene from this video to save the new cut."
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                if replay != nil {
                    self.forgetLastReplay()
                    self.notice = "This replay is unavailable or won’t fit. Your draft is unchanged."
                } else {
                    self.notice = "This cut is unavailable or won't fit. Your draft is unchanged."
                }
                self.busy = false
            }
        }
    }

    func saveDraft(callback: Bool) {
        guard composing, !busy, canManage, cuts == nil, let token, current(token), let connection, let source, source.enabled,
              let title = draft.title else { return }
        guard let instructions = draft.instructions(callback: callback) else {
            notice = callback
                ? "A callback needs up to 12 earlier scenes totaling at most 90 seconds, followed by the trigger scene."
                : "Choose at least one scene and keep the cut within 12 hours."
            return
        }
        busy = true
        notice = "Checking the source videos and saving your edit…"
        action = Task { @MainActor [weak self, additional = draft.additional] in
            do {
                let request = try await connection.draft(instructions, source: source, additional: additional, name: title)
                guard self?.current(token) == true else { return }
                let saved = try await connection.save(request)
                guard let self, self.current(token) else { return }
                self.clearEditor()
                self.saved(saved)
            } catch { self?.saveFailed(token) }
        }
    }

    func inspect(_ url: URL) {
        guard !busy, let token, current(token), let connection, canManage,
              let source, source.enabled else { return }
        busy = true
        notice = "Matching the instructions to your files…"
        action = Task { @MainActor [weak self] in
            do {
                let manifest = try await Task.detached(priority: .userInitiated) { try StoryManifest.read(url) }.value
                guard self?.current(token) == true else { return }
                let review: StoryImport
                do {
                    review = try await connection.inspect(manifest, source: source)
                } catch StoryImportError.otherCut where manifest.canCompare {
                    guard let self, self.current(token) else { return }
                    self.otherCut = manifest
                    self.busy = false
                    self.notice = nil
                    return
                }
                guard let self, self.current(token) else { return }
                self.review = review
                self.importName = review.name
                self.notice = nil
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.notice = switch error {
                case StoryImportError.ambiguous: "Multiple copies matched. No files were substituted."
                case StoryImportError.otherCut: "A different cut is required. No files were substituted."
                case StoryImportError.unavailable: "Open a video in this edit and check that all files are available."
                default: "Could not match the instructions. Choose a valid Ferrex Story JSON file."
                }
            }
        }
    }

    func compare() {
        guard canManage, !busy, let token, current(token), let connection,
              let source, let original = otherCut, review == nil else { return }
        busy = true
        notice = "Comparing picture and sound on your server…"
        action = Task { @MainActor [weak self] in
            do {
                let (review, changes) = try await connection.compare(original, target: source)
                guard let self, self.current(token) else { return }
                self.otherCut = nil
                self.review = review
                self.adjustments = changes
                self.reviewIndex = 0
                self.importName = review.name
                self.notice = nil
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.notice = "Both local copies must match the same title, with every scene confirmed by picture and sound. Nothing was imported."
            }
        }
    }

    func reviewStep(forward: Bool) {
        guard !busy, review != nil else { return }
        let target = reviewIndex + (forward ? 1 : -1)
        if adjustments.indices.contains(target) { reviewIndex = target }
    }

    func acceptImport() {
        guard !busy, canManage, let token, current(token), let connection, var request = review,
              adjustments.isEmpty || reviewIndex == adjustments.count - 1,
              let title = StoryDraft(name: importName).title else { return }
        request.name = title
        busy = true
        notice = "Importing instructions…"
        action = Task { @MainActor [weak self] in
            do {
                let saved = try await connection.save(request)
                guard let self, self.current(token) else { return }
                self.clearReview()
                self.saved(saved)
            } catch { self?.saveFailed(token) }
        }
    }

    private func saved(_ edit: StorySavedEdit) {
        edits = [edit] + (edits ?? [])
        busy = false
        notice = "Saved to your account."
    }

    private func saveFailed(_ token: UUID) {
        guard current(token) else { return }
        busy = false
        notice = "Could not confirm the save. Check saved edits before trying again."
    }

    func export(_ edit: StorySavedEdit) {
        guard !busy, canManage, let token, current(token), let connection, edits?.contains(edit) == true else { return }
        busy = true
        notice = nil
        action = Task { @MainActor [weak self] in
            do {
                let bytes = try await connection.export(edit)
                guard let self, self.current(token) else { return }
                self.exportBytes = bytes
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.notice = "This edit could not be exported."
            }
        }
    }

    func dismissExport() { exportBytes = nil }

    func remove(_ edit: StorySavedEdit) {
        guard !busy, !unverified, scenePicker == nil, let token, current(token), let connection, canManage,
              edits?.contains(edit) == true else { return }
        busy = true
        notice = nil
        action = Task { @MainActor [weak self] in
            do {
                try await connection.removeEdit(edit)
                guard let self, self.current(token) else { return }
                self.edits?.removeAll { $0.id == edit.id }
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.edits = nil
                self.notice = "Deletion could not be confirmed. Check saved edits again."
            }
        }
    }

    func browseScenes(_ edit: StorySavedEdit) {
        guard !busy, !unverified, scenePicker == nil, engine == nil, let token, current(token),
              let connection, canManage, source?.enabled == true, edits?.contains(edit) == true,
              edit.duration_ms > 0 else { return }
        busy = true
        notice = nil
        action = Task { @MainActor [weak self] in
            do {
                let manifest = try await connection.manifest(for: edit)
                guard let self, self.current(token), self.edits?.contains(edit) == true else { return }
                self.scenePicker = try StoryScenePicker(edit: edit, manifest: manifest)
                self.busy = false
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.notice = "Scenes are unavailable. Check saved edits again."
            }
        }
    }

    func closeScenes() {
        scenePicker = nil
        notice = nil
    }

    /// A dismissed confirmation cannot start a different edit, even if
    /// the scene list has been reopened in the same Story presentation.
    func playScene(index: Int, in pickerID: UUID) {
        guard let picker = scenePicker, picker.id == pickerID, picker.scenes.indices.contains(index) else { return }
        playConfirmed(picker.edit, at: picker.scenes[index].positionMS)
    }

    func playConfirmed(_ edit: StorySavedEdit, restart: Bool) {
        guard scenePicker == nil else { return }
        playConfirmed(edit, at: restart || !edit.resumable ? 0 : edit.position_ms)
    }

    /// Only the full-edit and scene confirmations may request unseen content.
    private func playConfirmed(_ edit: StorySavedEdit, at position: UInt64) {
        guard !busy, !unverified, let token, current(token), let connection, canManage,
              source?.enabled == true, edits?.contains(edit) == true, position < edit.duration_ms,
              engine == nil else { return }
        scenePicker = nil
        let selected = owner?.storyLanguages(token)
        let clock = StoryEditClock(edit, connection: connection, audioLanguage: selected?.audio,
                                   language: selected?.captions)
        editClock = clock
        editTitle = edit.name
        loadWindow(clock, at: position, token: token)
    }

    private func loadWindow(_ clock: StoryEditClock, at position: UInt64, token: UUID) {
        guard current(token), let connection else { leave(resume: false); return }
        busy = true
        notice = nil
        action = Task { @MainActor [weak self] in
            do {
                let page = try await clock.load(at: position)
                guard self?.current(token) == true else { return }
                let probe = try await connection.chunk(page.reel, first: 0, last: 0)
                guard let self, self.current(token) else { return }
                let loader = try CatalogResourceLoader(probe: probe, requireCurrent: connection.requireCurrent,
                    read: { try await connection.chunk(page.reel, first: $0, last: $1) })
                self.start(loader, reel: page.reel, token: token)
            } catch {
                guard let self, self.current(token) else { return }
                self.editUnavailable()
            }
        }
    }

    private func editUnavailable() {
        stopDecoder()
        busy = false
        scenePicker = nil
        edits = nil
        editClock?.cancelPrefetch()
        editClock = nil
        editTitle = nil
        notice = "The edit or its progress is unavailable. Open saved edits again."
    }

    func preview(_ mode: StoryMode, offset: UInt32 = 0) {
        // The movie exception can only be consumed by confirm(_:).
        guard mode != .movieSoFar else { return }
        requestReplay(mode, offset: offset)
    }

    func browseThreads() { requestReplay(.thread, browse: true) }

    func closeThreads() {
        threads = []
        notice = nil
    }

    func chooseThread(_ index: Int) {
        guard threads.indices.contains(index) else { return }
        requestReplay(.thread, phrase: threads[index])
    }

    private func requestReplay(_ mode: StoryMode, offset: UInt32 = 0, browse: Bool = false, phrase: String? = nil) {
        guard room == nil, !busy, !unverified, engine == nil, let token, current(token), let connection,
              let source, source.enabled, offset == 0 || (mode == .thread && more == offset) else { return }
        guard mode != .recent || source.pause_context == true, !includeEarlier || canManage else { return }
        interruptLookup()
        if offset == 0, !reportFailed, let context {
            if let reason = browse ? context.browseReason : context.reason(mode, query: phrase ?? query) {
                notice = reason
                return
            }
            if browse, context.earlier_unavailable != true, !context.threads.phrases.isEmpty {
                threads = context.threads.phrases
                notice = nil
                return
            }
            if mode == .callback, let suggestions = context.suggestions {
                threads = suggestions.phrases
                notice = "No clear match. Choose a phrase to replay earlier mentions."
                return
            }
        }
        let extended = includeEarlier && mode != .recent && mode != .movieSoFar
        let previous = offset == 0 ? nil : thread
        let position = previous?.position ?? self.position
        guard position <= self.position else { thread = nil; return }
        busy = true
        notice = browse ? "Looking for recurring names and phrases…" : "Preparing replay…"
        let original = query
        let text = mode == .thread ? (previous?.text ?? phrase ?? query) : ""
        let selected = owner?.storyLanguages(token)
        let captions = if let previous { previous.captions } else {
            StoryConnection.languageCode(selected?.captions) ?? Locale.current.language.languageCode?.identifier
        }
        let audio = if let previous { previous.audio } else { StoryConnection.languageCode(selected?.audio) }
        action = Task { @MainActor [weak self, reports] in
            await reports?.drain()
            guard self?.current(token) == true else { return }
            do {
                if browse {
                    let phrases = try await connection.threads(source, at: position, language: captions,
                                                               audioLanguage: audio, includeEarlier: extended)
                    guard let self, self.current(token), self.room == nil else { return }
                    self.threads = phrases
                    self.notice = phrases.isEmpty ? "No recurring phrases yet. Try entering a name or phrase." : nil
                    self.busy = false
                    return
                }
                let result = try await connection.preview(source, at: position, mode: mode, query: text,
                                                          offset: offset, language: captions, audioLanguage: audio,
                                                          includeEarlier: extended)
                guard self?.current(token) == true else { return }
                guard let reel = result.reel else {
                    self?.busy = false
                    self?.thread = nil
                    if let phrases = result.suggestedPhrases(for: mode) {
                        self?.threads = phrases
                        self?.notice = "No clear match. Choose a phrase to replay earlier mentions."
                    } else {
                        self?.notice = result.emptyNotice
                    }
                    return
                }
                let probe = try await connection.chunk(reel, first: 0, last: 0)
                guard let self, self.current(token) else { return }
                let loader = try CatalogResourceLoader(probe: probe, requireCurrent: connection.requireCurrent,
                    read: { try await connection.chunk(reel, first: $0, last: $1) })
                self.start(loader, reel: reel, token: token)
                if self.engine != nil {
                    // A temporary exception can’t seed an edit or export.
                    self.canRememberReplay = !extended && mode != .movieSoFar && mode != .recent
                    if !self.canRememberReplay { self.forgetLastReplay() }
                    self.threads = []
                    self.thread = mode == .thread && self.query == original
                        ? reel.next_offset.map { (offset: $0, position: position, captions: captions, audio: audio, text: text) } : nil
                }
            } catch {
                guard let self, self.current(token) else { return }
                self.busy = false
                self.notice = browse ? "Thread suggestions are unavailable. Try entering a name or phrase."
                    : "This replay is unavailable. Try again or return to the video."
            }
        }
    }

    func join(_ selection: StoryMode) {
        guard let room, room.ready, !busy, !unverified, engine == nil, together == nil,
              selection == .callback || selection == .recap, let token, current(token),
              let source, source.enabled, let connection else { return }
        busy = true
        notice = "Waiting for everyone to choose the same replay…"
        let group = StoryTogether(room, connection: connection)
        together = group
        action = Task { @MainActor [weak self, reports, position] in
            await reports?.drain()
            guard self?.current(token) == true else { return }
            do {
                let result = try await group.prepare(source: source, position: position, selection: selection)
                guard self?.current(token) == true else { group.end(); return }
                guard let reel = result else {
                    group.end()
                    self?.together = nil
                    self?.busy = false
                    self?.notice = "No earlier scenes could be replayed together."
                    return
                }
                let probe = try await connection.chunk(reel, first: 0, last: 0)
                guard self?.current(token) == true else { group.end(); return }
                let loader = try CatalogResourceLoader(probe: probe, requireCurrent: connection.requireCurrent,
                    read: { try await connection.chunk(reel, first: $0, last: $1) })
                self?.start(loader, reel: reel, token: token)
                while let self, self.current(token), self.together === group, let player = self.engine {
                    let ready = player.status == .readyToPlay && player.currentItem?.status == .readyToPlay
                        && player.currentItem?.isPlaybackBufferEmpty == false && player.timeControlStatus == .paused
                        && player.rate == 0 && player.currentTime().seconds.isFinite
                    try await group.heartbeat(ready: ready)
                    try await Task.sleep(for: .milliseconds(400))
                }
                group.end()
            } catch {
                group.end()
                guard let self, self.together === group else { return }
                if self.engine != nil || !self.current(token) { self.leave(resume: false); return }
                self.together = nil
                self.busy = false
                self.notice = "A shared replay is unavailable. The party is still paused."
            }
        }
    }

    private func start(_ resource: CatalogResourceLoader, reel: StoryReel, token: UUID,
                       captions: (AVMediaSelectionGroup, AVMediaSelectionOption)? = nil) {
        guard together != nil || owner?.activateStoryAudio(token) == true, current(token) else {
            resource.retire()
            if loader === resource { loader = nil }
            if current(token), editClock == nil, together == nil {
                busy = false
                exchangeRetry = exchange != nil
                notice = "Audio couldn’t start. Check your audio output and try again."
            } else {
                leave(resume: false)
            }
            return
        }
        busy = false
        let item = AVPlayerItem(asset: resource.asset)
        item.forwardPlaybackEndTime = CMTime(value: Int64(reel.duration_ms), timescale: 1_000)
        let player = AVPlayer(playerItem: item)
        player.allowsExternalPlayback = false
        player.actionAtItemEnd = .pause
        if let (group, option) = captions {
            // The first line matters. Select the temporary track on the
            // private item before even the first call to play().
            player.appliesMediaSelectionCriteriaAutomatically = false
            item.select(option, in: group)
            if group.allowsEmptySelection {
                captionGroup = group
                captionsEnabled = true
            }
        }
        loader = resource
        engine = player
        if replayOverlay == nil { replayOverlay = StoryReplayOverlay() }
        lastVerified = .now
        motionAt = .now
        lastTime = 0
        duration = Double(reel.duration_ms) / 1000
        remaining = secondsRemaining(at: 0)
        personalReel = together == nil && editClock == nil ? reel : nil
        origin = personalReel?.origin(at: 0)
        paused = together != nil
        if !paused { player.play() }
    }

    private func forgetLastReplay() {
        replayExpiry?.cancel()
        replayExpiry = nil
        lastReplay = nil
    }

    private func rememberReplay(at time: Double) {
        // Waiting on a probe or a paused decoder is not playback. The
        // personal reel is deliberately absent for parties and full edits.
        guard canRememberReplay, lastTime == 0, time.isFinite, time > 0, engine?.status == .readyToPlay,
              let reel = personalReel, lastReplay?.id != reel.id, canManage, let source, source.enabled else { return }
        forgetLastReplay()
        let replay = StoryLastReplay(reel, source: source)
        lastReplay = replay
        replayExpiry = Task { @MainActor [weak self, deadline = replay.expires] in
            do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return }
            if !Task.isCancelled { self?.lastReplay = nil }
        }
    }

    var canGoForward: Bool { personalReel?.sceneStart(from: origin, forward: true) != nil }
    var firstScene: Bool { personalReel?.moments?.first == origin }

    func changeScene(forward: Bool) {
        replayOverlay?.show()
        guard room == nil, together == nil, editClock == nil, let token, current(token),
              let engine, engine.currentItem?.status == .readyToPlay,
              ContinuousClock.now - lastVerified < .seconds(7),
              let ms = personalReel?.sceneStart(from: origin, forward: forward) else { return }
        motionAt = .now
        engine.seek(to: CMTime(value: Int64(ms), timescale: 1_000),
                    toleranceBefore: .zero, toleranceAfter: .zero)
    }

    func toggle() {
        guard room == nil, let token, current(token), let engine else { return }
        replayOverlay?.show()
        if paused {
            guard owner?.activateStoryAudio(token) == true, current(token), self.engine === engine else {
                leave(resume: false)
                return
            }
            motionAt = .now
            engine.play()
        } else {
            engine.pause()
            recordEdit(force: true)
        }
        paused.toggle()
    }

    // Only the private MP4 can be changed. Keep a manual choice through
    // edit windows, but never write it into the film's track preferences.
    private func loadCaptions(_ item: AVPlayerItem, token: UUID) {
        captionLoad = Task { @MainActor [weak self, weak item] in
            guard let item, let group = try? await item.asset.loadMediaSelectionGroup(for: .legible),
                  !Task.isCancelled, group.allowsEmptySelection,
                  let option = group.options.first(where: \.isPlayable),
                  let self, self.current(token), self.engine?.currentItem === item else { return }
            self.captionGroup = group
            let shown = item.currentMediaSelection.selectedMediaOption(in: group) != nil
            let enabled = self.captionChoice ?? (shown || self.owner?.storyLanguages(token).captions != nil)
            item.select(enabled ? option : nil, in: group)
            self.captionsEnabled = enabled
        }
    }

    func toggleCaptions() {
        replayOverlay?.show()
        guard let token, current(token), let item = engine?.currentItem, let enabled = captionsEnabled,
              let captionGroup, let option = captionGroup.options.first(where: \.isPlayable) else { return }
        item.select(enabled ? nil : option, in: captionGroup)
        captionChoice = !enabled
        captionsEnabled = !enabled
    }

    private func tick(_ token: UUID) {
        guard current(token), together?.expired != true else { leave(resume: false); return }
        if exchange != nil, busy, let exchangeDeadline, ContinuousClock.now >= exchangeDeadline {
            action?.cancel()
            exchangeUnavailable()
            return
        }
        if editClock?.failed == true { editUnavailable(); return }
        if !busy, engine == nil, let pausePoint, snapshot() != pausePoint {
            clearMoment()
            thread = nil
            threads = []
            notice = nil
            checkMoment()
        }
        guard let engine, let loader else { return }
        let now = ContinuousClock.now
        guard now - lastVerified < .seconds(7), engine.status != .failed,
              let item = engine.currentItem, item.status != .failed else {
            if exchange != nil { exchangeUnavailable() } else { leave() }
            return
        }
        if item.status == .readyToPlay, captionLoad == nil, exchange == nil { loadCaptions(item, token: token) }
        if now - lastVerified >= .seconds(2), probe == nil {
            probe = Task { @MainActor [weak self] in
                do {
                    try await loader.check()
                    guard let self, self.current(token), self.loader === loader else { return }
                    self.lastVerified = .now
                    self.probe = nil
                } catch {
                    guard let self, self.token == token, self.loader === loader else { return }
                    if self.exchange != nil, self.current(token) { self.exchangeUnavailable(error) }
                    else { self.leave() }
                }
            }
        }
        let clock = engine.currentTime()
        let at = clock.seconds
        if let together {
            guard let time = partyTime(together.room) else { leave(resume: false); return }
            let actual = at.isFinite ? UInt64(max(0, min(duration, at)) * 1_000) : 0
            switch together.command(serverUS: time, actualMS: actual, running: engine.rate != 0) {
            case .stop: leave(resume: false); return
            case .wait: return
            case .play(let start, let seek):
                if let seek {
                    engine.seek(to: CMTime(value: Int64(seek), timescale: 1_000),
                                toleranceBefore: .zero, toleranceAfter: .zero)
                }
                if start {
                    guard owner?.activateStoryAudio(token) == true, current(token), self.engine === engine else {
                        leave(resume: false)
                        return
                    }
                    motionAt = now
                    paused = false
                    engine.playImmediately(atRate: 1)
                }
            }
        }
        replayOverlay?.update(playing: !paused && engine.timeControlStatus == .playing, at: now)
        if at.isFinite {
            rememberReplay(at: at)
            let actual = item.duration.seconds
            let end = actual.isFinite && actual > 0 ? min(actual, duration) : duration
            if at > 0, at >= end - 0.02 {
                if let clock = editClock, let window = clock.window {
                    guard at + 0.25 >= duration else { editUnavailable(); return }
                    clock.observed(elapsedMS: window.reel.duration_ms, force: true)
                    if let next = window.next_ms {
                        stopDecoder(continuingEdit: true)
                        loadWindow(clock, at: next, token: token)
                        return
                    }
                }
                leave()
                return
            }
            remaining = secondsRemaining(at: at)
            if let personalReel {
                let elapsed = CMTimeConvertScale(clock, timescale: 1_000, method: .roundTowardZero)
                let moment = personalReel.origin(at: UInt64(max(0, elapsed.value)))
                if moment != origin { origin = moment }
            }
            // A long jump back can otherwise look like a stalled decoder
            // until playback reaches the old position again.
            if at > lastTime || (personalReel != nil && at < lastTime) {
                lastTime = at
                motionAt = now
                recordEdit()
            }
        }
        if !paused, now - motionAt >= .seconds(15) {
            if exchange != nil { exchangeUnavailable() } else { leave() }
        }
    }

    func leave(resume: Bool = true) {
        guard let token else { return }
        let restore = room == nil && resume && current(token)
        if current(token) {
            if let engine { rememberReplay(at: engine.currentTime().seconds) }
            recordEdit(force: true)
        }
        self.token = nil
        pendingRecap = nil
        clearMoment()
        action?.cancel()
        together?.end()
        together = nil
        monitor?.cancel()
        action = nil
        monitor = nil
        stopDecoder()
        captionChoice = nil
        exchange = nil
        exchangeRetry = false
        exchangeDeadline = nil
        scenePicker = nil
        edits = nil
        cuts = nil
        threads = []
        editClock?.cancelPrefetch()
        editClock = nil
        editTitle = nil
        composing = false
        clearReview()
        exportBytes = nil
        busy = false
        showing = false
        notice = nil
        owner?.endStoryHold(token, resume: restore)
        // Going back to a paused film should not immediately invite the
        // viewer back into the same replay. Keep only the key, no text.
        if restore { dismissedPause = snapshot() }
    }

    private func secondsRemaining(at time: Double) -> Int {
        let total = editClock?.window.map { Double($0.total_ms - $0.start_ms) / 1000 } ?? duration
        return Int(max(0, total - max(time, 0)).rounded(.up))
    }

    private func recordEdit(force: Bool = false) {
        guard let editClock, engine != nil, lastTime.isFinite, lastTime > 0 else { return }
        editClock.observed(elapsedMS: UInt64(min(lastTime, duration) * 1000), force: force)
    }

    private func stopDecoder(continuingEdit: Bool = false) {
        if continuingEdit { replayOverlay?.update(playing: false, at: .now) }
        else { replayOverlay = nil }
        probe?.cancel()
        probe = nil
        captionLoad?.cancel()
        captionLoad = nil
        captionGroup = nil
        captionsEnabled = nil
        engine?.pause()
        engine?.replaceCurrentItem(with: nil)
        engine = nil
        personalReel = nil
        canRememberReplay = false
        origin = nil
        loader?.retire()
        loader = nil
    }

    func retire() {
        binding = nil
        suspend()
    }

    func suspend() {
        leave(resume: false)
        clearExchangeClock()
        clearVisit()
        forgetLastReplay()
        loading?.cancel()
        loading = nil
        reports?.enqueue(evidence.interrupt())
        reports = nil
        file = nil
        room = nil
        connection = nil
        source = nil
        sourceUnavailable = false
        clearEditor()
        query = ""
        thread = nil
        unverified = false
    }
}

extension StoryController {
    /// Bypass enrollment and the history menu. The only input is a
    /// contiguous, already played stretch from this installation.
    @discardableResult
    func replayExchange() -> Bool {
        guard offersExchange, exchangeReady, !busy, beginHold(.open) else { return false }
        guard let window = exchangeClock.window(at: position) else {
            leave()
            clearExchangeClock()
            return false
        }
        exchange = window
        prepareExchange()
        return true
    }

    func prepareExchange() {
        guard let token, current(token), let connection, let source, source.tools == true, let exchange,
              room == nil, !busy, !unverified, engine == nil else { return }
        busy = true
        exchangeRetry = false
        exchangeDeadline = .now + .seconds(20)
        notice = nil
        let selected = owner?.storyLanguages(token)
        let audio = StoryConnection.languageCode(selected?.audio)
        let captions = StoryConnection.languageCode(selected?.captions) ?? audio
            ?? Locale.current.language.languageCode?.identifier
        action = Task { @MainActor [weak self] in
            do {
                let result = try await connection.replayExchange(source, from: exchange.lowerBound,
                    to: exchange.upperBound, captions: captions, audio: audio)
                guard !Task.isCancelled, self?.current(token) == true else { return }
                guard let reel = result.reel else {
                    self?.busy = false
                    self?.notice = result.exchangeNotice
                    return
                }
                let probe = try await connection.chunk(reel, first: 0, last: 0)
                guard !Task.isCancelled, self?.current(token) == true else { return }
                let resource = try CatalogResourceLoader(probe: probe, requireCurrent: connection.requireCurrent,
                    read: { try await connection.chunk(reel, first: $0, last: $1) })
                // Cancellation during the caption probe must retire every
                // outstanding byte read, before there is a player item.
                self?.loader = resource
                guard let group = try? await resource.asset.loadMediaSelectionGroup(for: .legible),
                      let option = group.options.first(where: \.isPlayable) else {
                    resource.retire()
                    throw NativeRequestError.undecodable
                }
                guard !Task.isCancelled, let self, self.current(token) else { resource.retire(); return }
                self.start(resource, reel: reel, token: token, captions: (group, option))
            } catch {
                guard !Task.isCancelled, let self, self.current(token) else { return }
                self.exchangeUnavailable(error)
            }
        }
    }

    private func exchangeUnavailable(_ error: Error? = nil) {
        stopDecoder()
        busy = false
        if let error, StoryConnection.needsFreshTitle(error) {
            exchangeRetry = false
            notice = "This replay is no longer available. You can still rewind or reopen the title."
            return
        }
        exchangeRetry = true
        notice = "Couldn’t load the captioned replay. You’re still at the same place."
    }

    func rewindInstead() -> Double? {
        guard exchange != nil, let token, current(token), engine == nil, !busy else { return nil }
        let target = max(0, Double(position) / 1_000 - 15)
        leave()
        return target
    }
}

extension StoryController {
    var hidden: Bool {
        preferences?.value(SettingsPreferenceKeys.hideStoryOnPause) ?? locallyHidden
    }

    func setHidden(_ value: Bool) {
        locallyHidden = value
        preferences?.set(value, for: SettingsPreferenceKeys.hideStoryOnPause)
        if value { stopPause() } else { dismissedPause = nil }
    }

    var canSuggest: Bool {
        !showing && !unverified && !hidden && room == nil && draft.marking == nil && source?.pause_context == true
            && (source?.enabled == true || (canManage && (!invited || suggestion != nil)))
    }

    /// The panel and a passive pause are deliberately distinct. A read never
    /// acquires audio, takes a hold, or asks the decoder to play or seek.
    private func snapshot() -> StoryPausePoint? {
        guard let owner, let source, room == nil, !unverified, permitted(),
              let connection, (try? connection.requireCurrent()) != nil,
              !includeEarlier || canManage else { return nil }
        let attempt: UUID
        let clock: UInt64
        let languages: (captions: String?, audio: String?)
        if let token, current(token) {
            attempt = token
            clock = position
            languages = owner.storyLanguages(token)
        } else {
            guard canSuggest, let pause = owner.pausedStory(file: source.file_id) else { return nil }
            attempt = pause.attempt
            clock = pause.positionMS
            languages = (pause.captions, pause.audio)
        }
        let captions = StoryConnection.languageCode(languages.captions) ?? Locale.current.language.languageCode?.identifier
        return StoryPausePoint(source: source, attempt: attempt, position: clock, captions: captions,
                               audio: StoryConnection.languageCode(languages.audio),
                               includeEarlier: includeEarlier, held: showing)
    }

    /// An explicit shortcut ignores the device's ambient preference. Wait
    /// for the actual decoder to reach the resolved start, including zero.
    func presentCatchUp(file: UUID, at start: UInt64) -> Bool {
        guard available, !showing, room == nil, source?.file_id == file,
              let clock = owner?.pausedStory(file: file)?.positionMS,
              max(clock, start) - min(clock, start) <= 1_000 else { return false }
        present(shortcut: .recap)
        return showing
    }

    func observePause() {
        guard !showing else { return }
        guard let point = snapshot() else { stopPause(); return }
        guard point != pausePoint, point != dismissedPause else { return }
        dismissedPause = nil
        clearMoment()
        guard !offered else { return }
        load(point, shortcut: .open)
    }

    func stopPause() {
        if !showing, pausePoint != nil { clearMoment() }
    }

    func dismiss(_ card: StoryPauseCard) {
        guard suggestion?.id == card.id else { return }
        // Keep only the key across temporary changes of control visibility.
        dismissedPause = pausePoint
        clearMoment()
    }

    func choose(_ card: StoryPauseCard, explore: Bool = false, alternate: Bool = false) {
        guard let suggestion, suggestion.id == card.id, let pausePoint, snapshot() == pausePoint else { return }
        if alternate, suggestion.canRead {
            guard let context else { return }
            self.suggestion = .make(context, canManage: canManage, includeEarlier: includeEarlier, reveal: true)
        } else if alternate {
            if let shortcut = suggestion.alternate { present(shortcut: shortcut) }
        } else {
            present(shortcut: explore ? .open : suggestion.choice)
        }
    }

    /// Context is advisory. After the consent check, an explicit action
    /// can take precedence over a slow suggestion without racing its reply.
    private func interruptLookup() {
        if loadingContext {
            clearMoment()
            contextFailed = true
        }
    }

    private func clearMoment() {
        lookup?.cancel()
        lookup = nil
        lookupID = nil
        pausePoint = nil
        suggestion = nil
        context = nil
        confirmation = nil
        contextFailed = false
        reportFailed = false
        loadingContext = false
    }

    private func clearVisit() {
        clearMoment()
        includeEarlier = false
        dismissedPause = nil
        invited = false
        offered = false
    }

    /// A details tap asks for a recap. It does not grant enrollment or
    /// permission to use missing history. Honor each decision separately.
    private func continueStory(_ token: UUID, shortcut: StoryPauseCard.Choice) {
        let requested = pendingRecap == token
        pendingRecap = nil
        checkMoment(shortcut: requested ? .recap : shortcut)
    }

    private func checkMoment(shortcut: StoryPauseCard.Choice = .open) {
        guard showing, let point = snapshot(), point.source.enabled else { return }
        guard point.source.pause_context == true else {
            if shortcut == .recap { requestReplay(.recap) }
            return
        }
        load(point, shortcut: shortcut)
    }

    private func load(_ point: StoryPausePoint, shortcut: StoryPauseCard.Choice) {
        guard let connection else { return }
        let id = UUID()
        lookupID = id
        pausePoint = point
        loadingContext = true
        reports?.enqueue(evidence.interrupt())
        lookup = Task { @MainActor [weak self, reports] in
            if !point.held {
                do { try await Task.sleep(for: .milliseconds(350)) } catch { return }
            }
            await reports?.drain()
            guard !Task.isCancelled, self?.lookupID == id, self?.snapshot() == point else { return }
            if !point.source.enabled {
                guard let self, self.canManage, !self.invited else { return }
                self.suggestion = StoryPauseCard.invitation()
                self.invited = true
                self.loadingContext = false
                return
            }
            let answer = try? await connection.context(point.source, at: point.position, language: point.captions,
                                                       audioLanguage: point.audio, includeEarlier: point.includeEarlier)
            guard let self, !Task.isCancelled, self.lookupID == id, self.snapshot() == point else { return }
            self.loadingContext = false
            self.context = answer
            self.contextFailed = answer == nil
            self.reportFailed = reports?.failed == true
            if point.held {
                switch shortcut {
                case .open: break
                case .callback: self.preview(.callback)
                case .recent: self.preview(.recent)
                case .recap:
                    // A missing history can lead straight to the applicable
                    // confirmation in the panel, without another empty call.
                    if self.reportFailed || answer?.reason(.recap) == nil { self.preview(.recap) }
                    else if self.offerEarlier { self.ask(.earlier, recap: true) }
                    else if self.offerMovie { self.ask(.movie, recap: true) }
                case .earlier: self.ask(.earlier, recap: true)
                case .movie: self.ask(.movie, recap: true)
                case .follow(let phrase):
                    guard answer?.followPhrase == phrase else {
                        self.notice = "That phrase is no longer available here. Choose another in Story."
                        return
                    }
                    self.requestReplay(.thread, phrase: phrase)
                }
            } else if let answer {
                if !self.reportFailed {
                    self.suggestion = .make(answer, canManage: self.canManage, includeEarlier: self.includeEarlier)
                    self.offered = self.suggestion != nil
                }
            }
        }
    }

    var offerEarlier: Bool {
        canManage && !includeEarlier && context?.can_include_earlier == true
    }
    var offerMovie: Bool {
        canManage && context?.can_recap_movie == true
    }

    func ask(_ kind: StoryConfirmation.Kind, recap: Bool = false) {
        guard !busy, !loadingContext, let token, current(token), engine == nil,
              let pausePoint, snapshot() == pausePoint,
              kind == .earlier ? offerEarlier : offerMovie else { return }
        confirmation = StoryConfirmation(kind: kind, token: token, position: position, recap: recap)
    }

    func cancelConfirmation() {
        guard let prompt = confirmation else { return }
        confirmation = nil
        // A direct reminder has no parent menu to return to.
        if prompt.recap { leave() }
    }

    func confirm(_ prompt: StoryConfirmation) {
        guard confirmation?.id == prompt.id else { return }
        confirmation = nil
        guard !busy, !loadingContext, engine == nil, current(prompt.token), prompt.position == position,
              let pausePoint, snapshot() == pausePoint else { return }
        if prompt.kind == .earlier, offerEarlier {
            changeScope(true, recap: prompt.recap)
        } else if prompt.kind == .movie, offerMovie {
            forgetLastReplay()
            requestReplay(.movieSoFar)
        }
    }

    func excludeEarlier() {
        guard includeEarlier, canManage, !busy, !loadingContext, let token, current(token), engine == nil else { return }
        changeScope(false)
    }

    private func changeScope(_ extended: Bool, recap: Bool = false) {
        clearMoment()
        includeEarlier = extended
        query = ""
        thread = nil
        threads = []
        notice = nil
        forgetLastReplay()
        checkMoment(shortcut: recap ? .recap : .open)
    }
}
