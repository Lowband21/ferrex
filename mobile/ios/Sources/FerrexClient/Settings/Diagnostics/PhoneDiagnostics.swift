import Foundation
import FerrexFoundation
#if os(iOS)
import MetricKit
#endif

/// The live recorder. Event history is process-local. Every share is a new
/// archive, retired on completion, cancellation, sign-out or expiry.
@MainActor
final class PhoneDiagnostics: DiagnosticsSource {
    /// The hosted client can exercise the real playback receiver without
    /// subscribing to diagnostic reports from the operating system.
    enum EventSources { case manual, playback, playbackAndCrashCounts }

    let log: NativeDiagnostics
    private let exports: NativeDiagnosticExports
    private let receivesPlayback: Bool
    var onExportExpired: (@MainActor (URL) -> Void)? {
        get { exports.onExpiry }
        set { exports.onExpiry = newValue }
    }
    #if os(iOS)
    private var crashCounts: CrashCountSubscriber?
    #endif

    init(build: AppBuildInfo = .main, temporaryDirectory: URL = FileManager.default.temporaryDirectory,
         sources: EventSources = .manual) {
        receivesPlayback = sources != .manual
        log = NativeDiagnostics(build: .init(version: build.version, build: build.build,
                                             osMajor: ProcessInfo.processInfo.operatingSystemVersion.majorVersion))
        exports = NativeDiagnosticExports(temporaryDirectory: temporaryDirectory)
        log.record(.launched)
        if receivesPlayback { PlaybackDiagnostics.install(log.playbackReceiver()) }
        #if os(iOS)
        if sources == .playbackAndCrashCounts {
            crashCounts = CrashCountSubscriber(log: log)
        }
        #endif
    }

    /// Begin one system delivery before counting the signals in its payload.
    nonisolated static func crashReceiver(for log: NativeDiagnostics) -> @Sendable (Int) -> Void {
        let record = log.eventReceiver()
        return { count in
            for _ in 0..<min(max(count, 0), 500) { record(.crashReported) }
        }
    }

    var isAvailable: Bool { true }

    func recordedSummary() async -> DiagnosticsRecordedSummary? {
        let counts = log.snapshot().counts
        return DiagnosticsRecordedSummary(playbackEvents: counts.playback, warnings: counts.playbackWarnings,
                                          errors: counts.playbackErrors, retainedCrashes: counts.crashes)
    }

    func exportBundle() async throws -> URL {
        try await exports.prepare(log.snapshot())
    }

    func resetRecording() {
        log.clear()
        if receivesPlayback { PlaybackDiagnostics.install(log.playbackReceiver()) }
    }

    func clearDiagnostics() async throws {
        try Task.checkCancellation()
        resetRecording()
        try exports.clear()
    }

    func discardExport(_ url: URL) { exports.discard(url) }
    func cancelExport() { exports.invalidate() }
}

#if os(iOS)
/// Count only the signals delivered during this run. No diagnostic payload,
/// exception details, call stack, metadata or timestamp enter our recorder.
private final class CrashCountSubscriber: NSObject, MXMetricManagerSubscriber {
    private let log: NativeDiagnostics

    init(log: NativeDiagnostics) {
        self.log = log
        super.init()
        MXMetricManager.shared.add(self)
    }

    deinit { MXMetricManager.shared.remove(self) }

    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        let record = PhoneDiagnostics.crashReceiver(for: log)
        let count = payloads.reduce(0) { min(500, $0 + ($1.crashDiagnostics?.count ?? 0)) }
        record(count)
    }
}
#endif
