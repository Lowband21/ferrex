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

    public init(keychainService: String, selectionKey: String, deviceName: String,
                capabilities: ConnectionCapabilities) {
        self.keychainService = keychainService
        self.selectionKey = selectionKey
        self.deviceName = Self.normalized(deviceName: deviceName)
        self.capabilities = ConnectionCapabilities(
            canQuit: false, canChangeServer: capabilities.canChangeServer,
            canResetConnection: capabilities.canResetConnection,
            canExportDiagnostics: capabilities.canExportDiagnostics, canClearCache: capabilities.canClearCache)
    }

    /// Android's phone and TV recovery actions except Quit. Diagnostics export
    /// stays off until the app can answer `NativeHostRequest.exportDiagnostics`.
    public static let phoneCapabilities = ConnectionCapabilities(
        canQuit: false, canChangeServer: true, canResetConnection: true,
        canExportDiagnostics: false, canClearCache: true)

    public static let engineering = NativeClientIdentity(
        keychainService: "app.ferrex.engineering", selectionKey: "engineering-selection-v1",
        deviceName: "Ferrex iOS Engineering",
        capabilities: ConnectionCapabilities(canQuit: false, canChangeServer: false, canResetConnection: false,
                                             canExportDiagnostics: false, canClearCache: false))

    static let fallbackDeviceName = "iPhone"

    static func normalized(deviceName: String) -> String {
        let trimmed = deviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return fallbackDeviceName }
        var scalars = String.UnicodeScalarView()
        scalars.append(contentsOf: trimmed.unicodeScalars.prefix(128))
        return String(scalars).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}
