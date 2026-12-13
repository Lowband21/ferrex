import Foundation
import FerrexPresentationCore

/// Who this app is to its server and to secure storage. The product app
/// supplies its own; `engineering` keeps the engineering app's existing
/// Keychain items readable.
public struct NativeClientIdentity: Sendable, Equatable {
    /// Keychain service for this app's sessions, device keys and selection.
    public let keychainService: String
    /// Secure-storage key of the remembered server and account selection.
    public let selectionKey: String
    /// The name this device signs in as. Trimmed, at most 128 Unicode scalars.
    public let deviceName: String
    /// Recovery actions the app can execute. iOS apps cannot quit, so `canQuit`
    /// is always false; each enabled action is answered by the owner or through
    /// `NativeHostRequest`.
    public let capabilities: ConnectionCapabilities
    /// The app version this device reports when it signs in. Trimmed, at most
    /// 64 Unicode scalars; "0" when empty.
    public let appVersion: String

    public init(keychainService: String, selectionKey: String, deviceName: String,
                capabilities: ConnectionCapabilities, appVersion: String = NativeClientIdentity.bundleVersion) {
        self.keychainService = keychainService
        self.selectionKey = selectionKey
        self.deviceName = Self.normalized(deviceName: deviceName)
        self.capabilities = ConnectionCapabilities(
            canQuit: false, canChangeServer: capabilities.canChangeServer,
            canResetConnection: capabilities.canResetConnection,
            canExportDiagnostics: capabilities.canExportDiagnostics, canClearCache: capabilities.canClearCache)
        let version = Self.trimmed(appVersion, limit: 64)
        self.appVersion = version.isEmpty ? "0" : version
    }

    /// The main bundle's `CFBundleShortVersionString`, or "0".
    public static var bundleVersion: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
    }

    /// Hosts without the product recorder use the same recovery actions
    /// except export. No iOS host offers programmatic Quit.
    public static let phoneCapabilities = phoneActions(canExportDiagnostics: false)

    public static func phoneActions(canExportDiagnostics: Bool) -> ConnectionCapabilities {
        ConnectionCapabilities(canQuit: false, canChangeServer: true, canResetConnection: true,
                               canExportDiagnostics: canExportDiagnostics, canClearCache: true)
    }

    public static let engineering = NativeClientIdentity(
        keychainService: "app.ferrex.engineering", selectionKey: "engineering-selection-v1",
        deviceName: "Ferrex iOS Engineering",
        capabilities: ConnectionCapabilities(canQuit: false, canChangeServer: false, canResetConnection: false,
                                             canExportDiagnostics: false, canClearCache: false))

    static let fallbackDeviceName = "iPhone"

    /// A user-facing label only. Never feed it back into a device or storage key.
    public static func displayName(_ input: String) -> String? {
        let name = input.trimmingCharacters(in: .whitespacesAndNewlines)
        // The server keeps the first 120 scalars and reserves room for
        // a suffix. The retained part must identify the device on its own.
        guard name.unicodeScalars.count <= 128,
              name.unicodeScalars.prefix(120).contains(where: {
                  !$0.properties.isWhitespace && !$0.properties.isDefaultIgnorableCodePoint
              }),
              !name.unicodeScalars.contains(where: {
                  $0.properties.generalCategory == .control || $0.properties.isBidiControl ||
                  $0.properties.generalCategory == .lineSeparator || $0.properties.generalCategory == .paragraphSeparator
              }) else { return nil }
        return name
    }

    static func normalized(deviceName: String) -> String {
        let name = trimmed(deviceName, limit: 128)
        return displayName(name) ?? fallbackDeviceName
    }

    private static func trimmed(_ value: String, limit: Int) -> String {
        var scalars = String.UnicodeScalarView()
        scalars.append(contentsOf: value.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.prefix(limit))
        return String(scalars).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
