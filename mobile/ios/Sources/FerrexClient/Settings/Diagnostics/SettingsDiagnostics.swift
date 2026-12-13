import Foundation
#if canImport(UIKit)
import UIKit
#endif
import FerrexFoundation
import FerrexPresentationCore

/// Counts the diagnostics recorder keeps for export.
public struct DiagnosticsRecordedSummary: Equatable, Sendable {
    public var playbackEvents: Int
    public var warnings: Int
    public var errors: Int
    public var retainedCrashes: Int

    public init(playbackEvents: Int, warnings: Int, errors: Int, retainedCrashes: Int) {
        self.playbackEvents = playbackEvents
        self.warnings = warnings
        self.errors = errors
        self.retainedCrashes = retainedCrashes
    }
}

public enum DiagnosticsSourceError: Error, Equatable, Sendable {
    case unavailable
}

/// The redacting diagnostics recorder: its counts, a redacted export bundle
/// and clearing only its own events and temporary exports.
@MainActor
public protocol DiagnosticsSource: AnyObject {
    var isAvailable: Bool { get }
    func recordedSummary() async -> DiagnosticsRecordedSummary?
    /// Writes a redacted bundle and returns its file, ready to share.
    func exportBundle() async throws -> URL
    func clearDiagnostics() async throws
    func discardExport(_ url: URL)
    func cancelExport()
}

public extension DiagnosticsSource {
    func discardExport(_ url: URL) {}
    func cancelExport() {}
}

/// The explicit "not in this build" diagnostics recorder.
@MainActor
public final class UnavailableDiagnosticsSource: DiagnosticsSource {
    public init() {}
    public var isAvailable: Bool { false }
    public func recordedSummary() async -> DiagnosticsRecordedSummary? { nil }
    public func exportBundle() async throws -> URL { throw DiagnosticsSourceError.unavailable }
    public func clearDiagnostics() async throws { throw DiagnosticsSourceError.unavailable }
}

/// Android `DiagnosticsActionStatus`.
public enum DiagnosticsActionStatus: Equatable, Sendable {
    case idle
    case running
    case succeeded(String)
    case failed(String)
}

/// Android `DiagnosticsPanelEvent`.
public enum DiagnosticsPanelEvent: Equatable, Sendable, SensitiveSessionValue {
    case exportStarted
    case exportSucceeded(fileName: String)
    case exportFailed(String)
    case clearRequested
    case clearCancelled
    case clearStarted
    case clearSucceeded
    case clearFailed(String)
    case dismissMessages
}

/// Android `DiagnosticsPanelState` and its reducer.
public struct DiagnosticsPanelState: Equatable, Sendable {
    public var exportStatus: DiagnosticsActionStatus = .idle
    public var clearStatus: DiagnosticsActionStatus = .idle
    public var clearConfirmationVisible = false

    public init() {}

    public var isBusy: Bool { exportStatus == .running || clearStatus == .running }

    public func reduced(_ event: DiagnosticsPanelEvent) -> DiagnosticsPanelState {
        var next = self
        switch event {
        case .exportStarted:
            next.exportStatus = .running
        case .exportSucceeded:
            next.exportStatus = .succeeded("The redacted diagnostics archive is ready to share.")
        case .exportFailed:
            next.exportStatus = .failed("Diagnostics export failed. Retry or go back.")
        case .clearRequested:
            next.clearConfirmationVisible = true
        case .clearCancelled:
            next.clearConfirmationVisible = false
        case .clearStarted:
            next.clearConfirmationVisible = false
            next.clearStatus = .running
        case .clearSucceeded:
            next.clearStatus = .succeeded("Diagnostic events and previous exports were cleared. "
                + "Server, sign-in, library data and playback state were kept.")
        case .clearFailed:
            next.clearConfirmationVisible = false
            next.clearStatus = .failed("Diagnostics clear failed. Retry or go back.")
        case .dismissMessages:
            next.exportStatus = .idle
            next.clearStatus = .idle
        }
        return next
    }
}

/// A shared diagnostics bundle waiting for the share sheet.
public struct DiagnosticsExport: Identifiable, Equatable, Sendable, SensitiveSessionValue {
    public let url: URL
    public var id: URL { url }

    public init(url: URL) { self.url = url }

    /// Share only a local archive with the recorder's fixed name. Round-trip
    /// through the path to exclude hosts, credentials, query strings, fragments
    /// and encoded separators that could change what a share recipient sees.
    static func accepts(_ file: URL) -> Bool {
        guard file.isFileURL, !file.hasDirectoryPath, file.lastPathComponent == NativeDiagnosticExports.fileName,
              !file.pathComponents.contains(".."), !file.pathComponents.contains(".") else { return false }
        return file.absoluteString == URL(fileURLWithPath: file.path, isDirectory: false).absoluteString
    }
}

/// One safe summary line (Android `DiagnosticsSummaryRow`).
public struct DiagnosticsSummaryRow: Equatable, Sendable {
    public let label: String
    public let value: String
}

/// This iPhone, as diagnostics describe it: model and system, never an
/// identifier for the device.
public struct SettingsDeviceSummary: Equatable, Sendable {
    public var model: String
    public var system: String
    public var hardware: String?

    public init(model: String, system: String, hardware: String? = nil) {
        self.model = model
        self.system = system
        self.hardware = hardware
    }

    #if canImport(UIKit)
    @MainActor
    public static func current() -> SettingsDeviceSummary {
        let model = UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
        return SettingsDeviceSummary(model: model, system: "iOS \(ProcessInfo.processInfo.operatingSystemVersion.majorVersion)")
    }
    #endif

    var safeDescription: String {
        let family = ["iPhone", "iPad"].contains(model) ? model : "Apple device"
        let version = system.dropFirst(4).split(separator: ".", omittingEmptySubsequences: false)
        guard system.hasPrefix("iOS "), (1...3).contains(version.count), version.allSatisfy({ part in
            guard let n = UInt8(part) else { return false }
            return String(n) == part
        }) else { return family }
        return family + " • iOS " + String(version[0])
    }
}

/// Android `DiagnosticsSummaryPresenter`: safe summaries only. Rows never
/// carry tokens, session or device identifiers, account keys or route URLs.
enum DiagnosticsSummaryPresenter {
    static let privacy = "Records event categories, counts, elapsed times, transfer size ranges, playback and audio state, and version details. "
        + "Your account, library, server address, credentials and crash reports stay out of the export."
    static let notRecorded = "Not recorded in this build"
    static let notConnected = "Sign-in is not connected in this build"

    static func rows(build: AppBuildInfo, device: SettingsDeviceSummary, state: NativeSessionState?,
                     connection: ConnectionView?, recorded: DiagnosticsRecordedSummary?) -> [DiagnosticsSummaryRow] {
        var rows: [DiagnosticsSummaryRow] = []
        let release = NativeDiagnosticBuild(version: build.version, build: build.build, osMajor: 0)
        var app = ["Ferrex"]
        if let version = release.version { app.append("v\(version)") } else { app.append("version not set in this build") }
        if let number = release.build { app.append("build \(number)") }
        rows.append(DiagnosticsSummaryRow(label: "App/build", value: app.joined(separator: " • ")))
        rows.append(DiagnosticsSummaryRow(label: "Device", value: device.safeDescription))
        let server = state == nil ? notConnected : (state?.server == nil ? "No server configured" : "Configured")
        rows.append(DiagnosticsSummaryRow(label: "Server", value: server))
        rows.append(DiagnosticsSummaryRow(label: "Session", value: sessionText(state)))
        let connectionText: String = switch connection?.state {
        case .ready: "Connected"
        case .connecting: "Connecting"
        case .signedOut, .loginExpired: "Sign-in needed"
        case .unavailable, .accessRejected, .clockMismatch: "Unavailable"
        case .noServer, nil: "Not started"
        }
        rows.append(DiagnosticsSummaryRow(label: "Connection", value: connectionText))
        if let recorded {
            rows.append(DiagnosticsSummaryRow(label: "Playback",
                value: "\(recorded.playbackEvents) retained event(s) • \(recorded.warnings) warning(s) • \(recorded.errors) error(s)"))
            rows.append(DiagnosticsSummaryRow(label: "Crash signals",
                value: "\(recorded.retainedCrashes) reported by the system. Reports are excluded."))
        } else {
            rows.append(DiagnosticsSummaryRow(label: "Playback", value: notRecorded))
            rows.append(DiagnosticsSummaryRow(label: "Crash signals", value: notRecorded))
        }
        rows.append(DiagnosticsSummaryRow(label: "Privacy", value: privacy))
        return rows
    }

    /// The native session phase in words; never the server, account or device.
    static func sessionText(_ state: NativeSessionState?) -> String {
        guard let state else { return notConnected }
        switch state {
        case .noServer: return "No server chosen"
        case .idle: return "Not connected"
        case .connecting: return "Connecting"
        case .signedOut: return "Signed out"
        case .authenticating: return "Signing in"
        case .ready: return "Signed in with verified access"
        case .expired: return "Sign-in expired"
        case .failed(let failure): return "Unavailable due to " + failureText(failure)
        }
    }

    static func failureText(_ failure: NativeSessionFailure) -> String {
        switch failure {
        case .connection: return "the server could not be reached or used"
        case .networkUnavailable: return "no network"
        case .localNetworkDenied: return "Local Network access is off"
        case .proxyChanged: return "the system proxy changed"
        case .backgrounded: return "paused in the background"
        case .secureStorageUnavailable: return "secure storage is locked"
        case .unavailable: return "the server is unavailable"
        case .accessRejected: return "content access was refused"
        case .clockMismatch: return "the server clock disagrees"
        }
    }
}

/// A server as settings show it: the host of an HTTPS server, or "Direct
/// connection" for a connection link. Display only; identity stays Rust's.
enum SettingsServerLabel {
    static func text(for server: ServerKey?) -> String? {
        guard let server, !server.isEmpty else { return nil }
        if server.hasPrefix("ferrex://") { return "Direct connection" }
        guard let components = URLComponents(string: server), let host = components.host, !host.isEmpty else {
            return "Ferrex server"
        }
        if let port = components.port {
            let defaultPort: Int? = switch components.scheme ?? "" {
            case "https": 443
            case "http": 80
            default: nil
            }
            if port != defaultPort { return "\(host):\(port)" }
        }
        return host
    }
}
