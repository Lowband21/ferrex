import Foundation
import Observation
import XCTest
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi
@testable import FerrexClient

/// A session the tests drive directly.
@MainActor
@Observable
final class SettingsFakeSession: AccountSettingsSession {
    var state: NativeSessionState
    var connection: ConnectionView?
    private(set) var performed: [ConnectionActionKind] = []

    init(state: NativeSessionState, connection: ConnectionView? = nil) {
        self.state = state
        self.connection = connection
    }

    func perform(_ action: ConnectionActionKind) {
        performed.append(action)
    }
}

/// An account service with scripted answers.
@MainActor
final class SettingsFakeAccountService: AccountServiceSource {
    var overviewAnswer: Result<AccountOverview, AccountServiceError> = .failure(.unavailable)
    var subtitleAnswer: Result<AccountSubtitleMode?, AccountServiceError> = .success(.auto)
    var saveAnswer: (AccountSubtitleMode) -> Result<AccountSubtitleMode?, AccountServiceError> = { .success($0) }
    /// Runs before every answer, e.g. to switch accounts mid-request.
    var beforeAnswer: (@MainActor () -> Void)?
    private(set) var saved: [AccountSubtitleMode] = []

    func overview() async throws -> AccountOverview {
        beforeAnswer?()
        return try overviewAnswer.get()
    }

    func subtitleMode() async throws -> AccountSubtitleMode? {
        beforeAnswer?()
        return try subtitleAnswer.get()
    }

    func setSubtitleMode(_ mode: AccountSubtitleMode) async throws -> AccountSubtitleMode? {
        saved.append(mode)
        beforeAnswer?()
        return try saveAnswer(mode).get()
    }
}

@MainActor
final class SettingsFakeLibrary: SettingsLibrarySource {
    var status: SettingsLibraryStatus = .fresh(titles: 12)
    var canClearSelected = true
    private(set) var refreshes = 0
    private(set) var clears = 0

    func refresh() { refreshes += 1 }
    func clearSelected() { clears += 1 }
}

enum SettingsFakeFailure: Error { case failed }

/// Counts calls from main-actor closures.
@MainActor
final class SettingsCallCounter {
    var count = 0
}

@MainActor
final class SettingsFakeDiagnostics: DiagnosticsSource {
    var isAvailable = true
    var recorded = DiagnosticsRecordedSummary(playbackEvents: 3, warnings: 1, errors: 0, retainedCrashes: 2)
    var exportAnswer: Result<URL, SettingsFakeFailure> = .success(URL(fileURLWithPath: "/tmp/ferrex-diagnostics.zip"))
    var clearFails = false
    private(set) var clears = 0

    func recordedSummary() async -> DiagnosticsRecordedSummary? { recorded }
    var delay = false
    var gate: CheckedContinuation<Void, Never>?
    var discarded: [URL] = []
    private(set) var exports = 0
    func exportBundle() async throws -> URL {
        exports += 1
        if delay { await withCheckedContinuation { gate = $0 } }
        return try exportAnswer.get()
    }
    func discardExport(_ url: URL) { discarded.append(url) }
    func clearDiagnostics() async throws {
        if clearFails { throw SettingsFakeFailure.failed }
        clears += 1
    }
}

/// A preference store in its own `UserDefaults` suite; remove it with
/// `UserDefaults.standard.removePersistentDomain(forName:)` when done.
@MainActor
func makeSettingsStore(suite: String = "ferrex.settings.tests.\(UUID().uuidString)") -> (UserDefaultsPreferenceStore, String) {
    (UserDefaultsPreferenceStore(suiteName: suite), suite)
}

/// The shared lifecycle's real Ready view: a canonical connection-lifecycle
/// trace replayed through `ConnectionLifecycleHandle`, so recovery actions,
/// their copy and availability come from Rust, not from the test.
func settingsReadyConnectionView() throws -> ConnectionView {
    let fixtures = try PresentationCorpus.fixtures("connection-lifecycle")
    let fixture = try XCTUnwrap(fixtures.first { $0.name == "c6_lease_client_2s_ahead_ready.json" })
    let events = try XCTUnwrap(try field(fixture.json, "events") as? [Any])
    let handle = ConnectionLifecycleHandle()
    var latest: ConnectionView?
    for value in events {
        let timed = try object(value)
        let step = handle.step(event: try decode(field(timed, "event")), now: try decode(field(timed, "now")))
        if let view = step.view { latest = view }
    }
    return try XCTUnwrap(latest)
}

/// A Ready session state built from the replayed view, optionally for
/// another account on another server.
func settingsReadyState(_ view: ConnectionView, account: AccountKey? = nil, server: ServerKey? = nil,
                        deviceID: UUID = UUID(), deviceSessionID: UUID = UUID()) throws -> NativeSessionState {
    guard case .ready(let authority, let access) = view.state else {
        throw FixtureError.invalid("The replayed trace does not end Ready")
    }
    let bound = Authority(account: account ?? authority.account, server: server ?? authority.server,
                          epoch: authority.epoch, corpusRevision: authority.corpusRevision)
    return .ready(NativeSessionIdentity(authority: bound, access: access, deviceID: deviceID,
                                        deviceSessionID: deviceSessionID))
}
