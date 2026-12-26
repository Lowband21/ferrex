import Foundation
import FerrexFoundation

/// Serialize compare-and-set writes on the separate edit timeline. A page
/// cannot advance until the previous page's final checkpoint is acknowledged.
@MainActor
final class StoryEditClock {
    let edit: StorySavedEdit
    private let connection: StoryConnection
    private let audioLanguage: String?
    private let language: String?
    private var revision: UInt64
    private var last: UInt64 = 0
    private var pending: UInt64?
    private var writer: Task<Void, Never>?
    private var ahead: Task<StoryWindow?, Never>?
    private var requestedAt = ContinuousClock.now
    private(set) var window: StoryWindow?
    private(set) var failed = false

    init(_ edit: StorySavedEdit, connection: StoryConnection, audioLanguage: String? = nil, language: String? = nil) {
        self.edit = edit
        self.connection = connection
        self.audioLanguage = StoryConnection.languageCode(audioLanguage)
        self.language = StoryConnection.languageCode(language)
        self.revision = edit.revision
    }

    func load(at position: UInt64) async throws -> StoryWindow {
        try await drain()
        guard window == nil || window?.next_ms == position else { throw NativeRequestError.invalidPath }
        let page: StoryWindow
        if let staged = await ahead?.value, staged.start_ms == position,
           ContinuousClock.now - requestedAt < .seconds(300) {
            try Task.checkCancellation()
            try connection.requireCurrent()
            page = staged
        } else {
            // A concurrent checkpoint can invalidate a speculative request.
            // Only an acknowledged revision can open the page synchronously.
            page = try await connection.explicitWindow(edit, revision: revision, at: position,
                                                       audioLanguage: audioLanguage, language: language)
        }
        ahead = nil
        window = page
        // A short preroll at a scene boundary is decoder setup. Leaving in
        // that interval must not move an existing bookmark backwards.
        last = position
        return page
    }

    func drain() async throws {
        await writer?.value
        try Task.checkCancellation()
        if failed { throw NativeRequestError.stale }
    }

    func observed(elapsedMS: UInt64, force: Bool = false) {
        guard let window, !failed else { return }
        let at = window.start_ms + min(elapsedMS, window.reel.duration_ms)
        if let next = window.next_ms, at < next, next - at <= 30_000, !force,
           ahead == nil, writer == nil, at - min(last, at) < 15_000 {
            requestedAt = .now
            // Reserve only a bounded server window. Byte reads and audio
            // still wait for the user's current player and a fresh probe.
            ahead = Task { @MainActor [connection, edit, revision, audioLanguage, language] in
                try? await connection.explicitWindow(edit, revision: revision, at: next,
                                                     audioLanguage: audioLanguage, language: language)
            }
        }
        guard at > last, force || at - last >= 15_000 else { return }
        last = at
        pending = at
        guard writer == nil else { return }
        writer = Task { @MainActor in
            while let target = pending {
                pending = nil
                do {
                    revision = try await connection.checkpoint(edit, revision: revision, window: window, at: target)
                } catch {
                    failed = true
                    pending = nil
                    break
                }
            }
            writer = nil
        }
    }

    func cancelPrefetch() {
        ahead?.cancel()
        ahead = nil
    }
}
