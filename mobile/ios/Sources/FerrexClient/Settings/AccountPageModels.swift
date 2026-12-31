import Foundation
import Observation
import FerrexFoundation

/// An unavailable read leaves the current draft usable. Only an unsuccessful
/// account action needs an immediate answer.
public struct AccountPageNotice: Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        case confirmation, unavailable, failedAction
    }

    public let message: String
    public let kind: Kind
    public var isError: Bool { kind != .confirmation }

    public init(_ message: String, isError: Bool = false) {
        self.message = message
        kind = isError ? .failedAction : .confirmation
    }

    public init(unavailable message: String) {
        self.message = message
        kind = .unavailable
    }
}

public enum AccountPageLoad: Equatable, Sendable {
    case idle, loading, loaded, failed
}

// MARK: Profile

/// Android's "profile" route: display name and password. Passwords live only
/// in this page's memory and are cleared after every save attempt.
@MainActor
@Observable
public final class AccountProfilePage {
    public private(set) var profile: AccountProfile?
    public private(set) var state: AccountPageLoad = .idle
    public private(set) var busy = false
    public var displayName = ""
    public var currentPassword = ""
    public var newPassword = ""
    public var confirmPassword = ""
    public private(set) var notice: AccountPageNotice?
    /// The password changed, or may have: this session has to sign in again.
    public private(set) var mustSignIn = false

    private let source: any AccountProfileSource
    private let isCurrent: @MainActor () -> Bool

    public init(source: any AccountProfileSource, isCurrent: @escaping @MainActor () -> Bool = { true }) {
        self.source = source
        self.isCurrent = isCurrent
    }

    public func loadIfNeeded() async {
        if state == .idle { await reload() }
    }

    public func reload() async {
        guard isCurrent() else { return }
        guard !busy else { return }
        state = .loading
        do {
            let loaded = try await source.profile()
            guard isCurrent() else { return }
            // A draft the user typed (kept after a failed save) survives a refresh.
            if profile == nil || displayName == profile?.displayName { displayName = loaded.displayName }
            profile = loaded
            state = .loaded
            clearErrorNotice()
        } catch is CancellationError {
            if state == .loading { state = .idle }
        } catch {
            guard isCurrent() else { return }
            state = .failed
            notice = AccountPageNotice(unavailable: "Could not load your profile. Pull to refresh.")
        }
    }

    /// Both new-password fields are filled and differ.
    public var passwordsDiffer: Bool {
        !newPassword.isEmpty && !confirmPassword.isEmpty && newPassword != confirmPassword
    }

    /// Something changed, and a new password is confirmed and has the current one.
    public var canSave: Bool {
        guard let profile, !busy, !mustSignIn else { return false }
        let renamed = trimmedName != profile.displayName
        guard renamed || !newPassword.isEmpty else { return false }
        return newPassword.isEmpty || (newPassword == confirmPassword && !currentPassword.isEmpty)
    }

    public func save() async {
        guard isCurrent() else { return }
        guard canSave else { return }
        let change = newPassword.isEmpty ? nil : AccountPasswordChange(current: currentPassword, new: newPassword)
        busy = true
        notice = nil
        defer {
            busy = false
            currentPassword = ""
            newPassword = ""
            confirmPassword = ""
        }
        do {
            let result = try await source.save(displayName: trimmedName, password: change)
            guard isCurrent() else { return }
            switch result {
            case .saved(let saved):
                profile = saved
                displayName = saved.displayName
                notice = AccountPageNotice("Profile saved.")
            case .passwordChanged:
                mustSignIn = true
                notice = AccountPageNotice("Password changed. Sign in again.")
            }
        } catch is CancellationError {
            return
        } catch AccountPageError.uncertain where change != nil {
            guard isCurrent() else { return }
            mustSignIn = true
            notice = AccountPageNotice("The password result is uncertain. Sign in to check it.", isError: true)
        } catch AccountPageError.refused {
            guard isCurrent() else { return }
            notice = AccountPageNotice("The server refused the change. Check your current password and try again.",
                                       isError: true)
        } catch {
            guard isCurrent() else { return }
            notice = AccountPageNotice("Could not save your profile. Your draft is kept.", isError: true)
        }
    }

    private var trimmedName: String { displayName.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func clearErrorNotice() {
        if notice?.isError == true { notice = nil }
    }
}

// MARK: Devices

/// One device as the Devices page shows it (Android `AdminDeviceRow` and
/// `AccountDevicePresentation`).
public struct AccountDeviceRow: Identifiable, Equatable, Sendable {
    public let device: AccountDevice
    /// The id's last 12 hex digits ("…" first), or the whole id if another
    /// device shares them.
    public let identifier: String
    public let isCurrent: Bool
    /// The current device session is known, so "this device" is certain.
    public let currentKnown: Bool

    public var id: String { device.id }

    var displayName: String? { NativeClientIdentity.displayName(device.name) }
    public var title: String { displayName ?? "Unnamed device" }

    func replacementName(_ proposed: String) -> String? {
        guard let name = NativeClientIdentity.displayName(proposed), name != displayName else { return nil }
        return name
    }

    public var detail: String { "\(AccountDevicePresenter.platformName(device.platform)) · Device \(identifier)" }

    /// When it was last active or seen, if the server said.
    public var activity: Date? { device.lastActivity ?? device.lastSeen }

    public var activityLabel: String {
        device.lastActivity != nil ? "Last active" : device.lastSeen != nil ? "Last seen" : "Activity unavailable"
    }

    public var status: String { (device.revoked ? "Revoked" : "Active") + (device.pinConfigured ? " · PIN set" : "") }
}

/// A change to a specific registration waiting for confirmation.
public struct AccountDeviceRemoval: Equatable, Sendable {
    public enum Action: Equatable, Sendable {
        case revoke, forgetTrust, remove
    }

    public let row: AccountDeviceRow
    public let action: Action

    var allowed: Bool {
        switch action {
        case .revoke: !row.device.revoked
        case .forgetTrust: !row.device.revoked && row.device.remembered
        case .remove: true
        }
    }

    public var title: String {
        switch action {
        case .revoke: "Revoke access?"
        case .forgetTrust: "Forget trusted device?"
        case .remove: "Remove device?"
        }
    }

    var notice: String {
        switch action {
        case .revoke: "Device access revoked."
        case .forgetTrust: "Trust forgotten."
        case .remove: "Device removed. Its name is available again."
        }
    }

    func confirmed(by after: AccountDevice?) -> Bool {
        switch action {
        case .revoke: after?.revoked ?? true
        case .forgetTrust: after.map { !$0.remembered || $0.revoked } ?? true
        case .remove: after == nil
        }
    }

    public var message: String {
        let target = [row.title, row.isCurrent ? "This device" : nil, row.detail].compactMap { $0 }.joined(separator: "\n")
        let consequence = switch action {
        case .revoke: "End this device’s sessions. It will stay on the list and keep its name."
        case .forgetTrust: "Forget this account’s remembered trust on the device and end its sessions there."
        case .remove: "Remove this device from your account and free its name. Any active sessions on it will end."
        }
        let effect = row.isCurrent ? "\nYour current session will end. Sign in with your password to continue."
            : row.currentKnown ? "" : "\nIf you are using this device, you will be signed out."
        return target + "\n\n" + consequence + effect
    }
}

enum AccountDevicePresenter {
    static func rows(_ devices: [AccountDevice], currentDeviceSessionID: UUID?) -> [AccountDeviceRow] {
        let current = currentDeviceSessionID?.uuidString.lowercased()
        let hexes = devices.map { hex($0.id) }
        return devices.enumerated().map { index, device in
            let digits = hexes[index]
            let suffix = String(digits.suffix(12))
            let unique = !hexes.enumerated().contains { other, otherDigits in
                other != index && devices[other].id != device.id && otherDigits.hasSuffix(suffix)
            }
            let identifier = digits.count > 12 && unique ? "…" + suffix : device.id
            return AccountDeviceRow(device: device, identifier: identifier,
                                    isCurrent: current != nil && device.id.lowercased() == current,
                                    currentKnown: current != nil)
        }
    }

    static func platformName(_ platform: String?) -> String {
        switch (platform ?? "").lowercased() {
        case "android": "Android"
        case "ios": "iOS"
        case "tvos": "tvOS"
        case "webos": "webOS"
        case "tizen": "Tizen"
        case "macos": "macOS"
        case "linux": "Linux"
        case "windows": "Windows"
        case "web": "Web"
        default: "Unknown"
        }
    }

    private static func hex(_ id: String) -> String { id.replacingOccurrences(of: "-", with: "") }
}

/// The account's registered devices and their access.
@MainActor
@Observable
public final class AccountDevicesPage {
    public private(set) var rows: [AccountDeviceRow] = []
    public private(set) var state: AccountPageLoad = .idle
    public private(set) var busy = false
    public private(set) var notice: AccountPageNotice?
    public private(set) var mustSignIn = false
    public var removal: AccountDeviceRemoval?

    private let source: any AccountDevicesSource
    @ObservationIgnored private var listRequest: UInt64 = 0
    private let currentDeviceSessionID: UUID?
    private let isCurrent: @MainActor () -> Bool

    public init(source: any AccountDevicesSource, currentDeviceSessionID: UUID?,
                isCurrent: @escaping @MainActor () -> Bool = { true }) {
        self.source = source
        self.currentDeviceSessionID = currentDeviceSessionID
        self.isCurrent = isCurrent
    }

    public var isConfirmingRemoval: Bool {
        get { removal != nil }
        set { if !newValue { removal = nil } }
    }

    public func loadIfNeeded() async {
        if state == .idle { await reload() }
    }

    public func reload() async {
        // Pull-to-refresh can overlap the first load. Never let an earlier
        // list replace a newer label or a trust change confirmed by readback.
        guard !Task.isCancelled, !busy, !mustSignIn, isCurrent() else { return }
        listRequest &+= 1
        let request = listRequest
        state = .loading
        do {
            let devices = try await source.devices()
            try Task.checkCancellation()
            guard request == listRequest, isCurrent() else { return }
            rows = AccountDevicePresenter.rows(devices, currentDeviceSessionID: currentDeviceSessionID)
            state = .loaded
            if notice?.isError == true { notice = nil }
        } catch {
            guard request == listRequest, isCurrent() else { return }
            if Task.isCancelled || error is CancellationError {
                state = .idle
                return
            }
            state = .failed
            notice = AccountPageNotice(unavailable: "Could not load your devices. Pull to refresh.")
        }
    }

    /// Read this account's list after a write. An interrupted request can
    /// still take effect, and the server can adjust a confirmed name.
    private func readBack() async -> [AccountDevice]? {
        guard !Task.isCancelled, isCurrent(), let devices = try? await source.devices(),
              isCurrent(), !Task.isCancelled else { return nil }
        rows = AccountDevicePresenter.rows(devices, currentDeviceSessionID: currentDeviceSessionID)
        state = .loaded
        return devices
    }

    private func mayChange(_ row: AccountDeviceRow) -> Bool {
        !Task.isCancelled && !busy && !mustSignIn && isCurrent() && state == .loaded && rows.contains(row)
    }

    public func requestRemoval(of row: AccountDeviceRow, action: AccountDeviceRemoval.Action) {
        let change = AccountDeviceRemoval(row: row, action: action)
        guard mayChange(row), change.allowed else { return }
        removal = change
    }

    public func confirm(_ confirmed: AccountDeviceRemoval) async {
        guard isCurrent(), removal == nil || removal == confirmed else { return }
        removal = nil
        guard mayChange(confirmed.row), confirmed.allowed else { return }
        busy = true
        defer { busy = false }
        do {
            switch confirmed.action {
            case .revoke: try await source.removeAccess(device: confirmed.row.id)
            case .forgetTrust: try await source.forgetTrust(device: confirmed.row.id)
            case .remove: try await source.removeDevice(device: confirmed.row.id)
            }
            guard isCurrent() else { return }
            if confirmed.row.isCurrent {
                rows = []
                mustSignIn = true
                notice = AccountPageNotice("Your session on this iPhone ended. Sign in with your password to continue.")
                return
            }
            notice = AccountPageNotice(confirmed.notice)
        } catch is CancellationError {
            return
        } catch AccountPageError.refused {
            guard isCurrent() else { return }
            notice = AccountPageNotice("The device was not changed. Pull to refresh and try again.", isError: true)
            return
        } catch {
            guard isCurrent() else { return }
            // The change may have happened: decide from what the server now lists.
            guard let devices = await readBack() else {
                guard isCurrent(), !Task.isCancelled else { return }
                notice = AccountPageNotice("The result could not be confirmed. Refresh before trying again.", isError: true)
                return
            }
            let after = devices.first { $0.id == confirmed.row.id }
            guard confirmed.confirmed(by: after) else {
                notice = AccountPageNotice("The result could not be confirmed. Refresh before trying again.", isError: true)
                return
            }
            if confirmed.row.isCurrent {
                mustSignIn = true
                notice = AccountPageNotice("Your session on this iPhone ended. Sign in with your password to continue.")
            } else {
                notice = AccountPageNotice(confirmed.notice)
            }
            return
        }
        busy = false
        await reload()
    }

    /// A queued save must still refer to this login and displayed registration.
    /// Use the same label rules as registration, without silently truncating.
    public func rename(_ row: AccountDeviceRow, to name: String) async {
        guard mayChange(row), let trimmed = row.replacementName(name) else { return }
        busy = true
        defer { busy = false }
        let confirmed: Bool
        do {
            try await source.rename(device: row.id, to: trimmed)
            confirmed = true
        } catch is CancellationError {
            return requireRenameRefresh()
        } catch AccountPageError.refused {
            guard isCurrent() else { return }
            notice = AccountPageNotice("The device name was not saved.", isError: true)
            return
        } catch {
            confirmed = false
        }

        // A successful rename can restore the same suffix or shorten a long
        // proposal. Keep actions disabled until this registration is read back.
        guard let devices = await readBack(), isCurrent(), !Task.isCancelled,
              let actual = devices.first(where: { $0.id == row.id }),
              let saved = NativeClientIdentity.displayName(actual.name) else { return requireRenameRefresh() }
        if saved == trimmed {
            notice = AccountPageNotice("Device name saved.")
        } else if saved != row.displayName {
            // A read alone cannot distinguish server allocation from an edit
            // on another device. Show the current list in either case.
            notice = AccountPageNotice("The server lists a different name. Check the updated device list.")
        } else if confirmed {
            notice = AccountPageNotice("The server kept the current name. Try a different name.", isError: true)
        } else {
            requireRenameRefresh()
        }
    }

    private func requireRenameRefresh() {
        guard isCurrent() else { return }
        // A cancelled write can still reach the server. Disable actions on
        // the old rows until a fresh list confirms the current registration.
        state = .failed
        notice = AccountPageNotice("Could not confirm the device name. Pull to refresh before editing.", isError: true)
    }
}

// MARK: Sessions

/// Android's "sessions" route: active sign-ins and signing one out.
@MainActor
@Observable
public final class AccountSignInsPage {
    public private(set) var signIns: [AccountSignIn] = []
    public private(set) var state: AccountPageLoad = .idle
    public private(set) var busy = false
    public private(set) var notice: AccountPageNotice?
    public var pendingSignOut: AccountSignIn?

    private let source: any AccountSignInsSource
    private let isCurrent: @MainActor () -> Bool

    public init(source: any AccountSignInsSource, isCurrent: @escaping @MainActor () -> Bool = { true }) {
        self.source = source
        self.isCurrent = isCurrent
    }

    public var isConfirmingSignOut: Bool {
        get { pendingSignOut != nil }
        set { if !newValue { pendingSignOut = nil } }
    }

    public func loadIfNeeded() async {
        if state == .idle { await reload() }
    }

    public func reload() async {
        guard isCurrent() else { return }
        state = .loading
        do {
            let loaded = try await source.signIns()
            guard isCurrent() else { return }
            signIns = loaded
            state = .loaded
            if notice?.isError == true { notice = nil }
        } catch is CancellationError {
            if state == .loading { state = .idle }
        } catch {
            guard isCurrent() else { return }
            state = .failed
            notice = AccountPageNotice(unavailable: "Could not load your sessions. Pull to refresh.")
        }
    }

    public func requestSignOut(_ signIn: AccountSignIn) {
        guard !busy else { return }
        pendingSignOut = signIn
    }

    public func confirmSignOut(_ signIn: AccountSignIn) async {
        guard isCurrent() else { return }
        if pendingSignOut == signIn { pendingSignOut = nil }
        guard !busy else { return }
        busy = true
        defer { busy = false }
        do {
            try await source.signOut(signIn: signIn.id)
            guard isCurrent() else { return }
            notice = AccountPageNotice("Session signed out.")
        } catch is CancellationError {
            return
        } catch AccountPageError.refused {
            guard isCurrent() else { return }
            notice = AccountPageNotice("The session was not signed out. Pull to refresh and try again.", isError: true)
            return
        } catch {
            guard isCurrent() else { return }
            // Decide from the list read back: a session no longer listed was signed out.
            guard let loaded = try? await source.signIns(), isCurrent() else {
                notice = AccountPageNotice("The result could not be confirmed. Refresh before trying again.", isError: true)
                return
            }
            signIns = loaded
            state = .loaded
            notice = loaded.contains(where: { $0.id == signIn.id })
                ? AccountPageNotice("The result could not be confirmed. Refresh before trying again.", isError: true)
                : AccountPageNotice("Session signed out.")
            return
        }
        busy = false
        await reload()
    }
}

// MARK: Administration

/// Keep the directory and editors bound to the same authenticated visit.
@MainActor
@Observable
public final class AdministrationListPage {
    @ObservationIgnored private var revision: UInt64 = 0
    private var loadedSession: FeatureSession?
    public let page: AdministrationPage
    public private(set) var users: [AdministrationUser] = []
    public private(set) var roles: [AdministrationRole] = []
    public private(set) var libraries: [AdministrationLibrary] = []
    public private(set) var state: AccountPageLoad = .idle
    public private(set) var notice: AccountPageNotice?
    public var query = ""

    private let source: any AdministrationSource
    private let isCurrent: @MainActor () -> Bool

    public init(page: AdministrationPage, source: any AdministrationSource,
                isCurrent: @escaping @MainActor () -> Bool = { true }) {
        self.page = page
        self.source = source
        self.isCurrent = isCurrent
    }

    /// Android's user search: username and display name, ignoring case.
    public var filteredUsers: [AdministrationUser] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return users }
        return users.filter { "\($0.username) \($0.displayName)".localizedCaseInsensitiveContains(needle) }
    }

    public func loadIfNeeded() async {
        if state == .idle { await reload() }
    }

    public func reload() async {
        guard isCurrent() else { return }
        revision &+= 1
        let ticket = revision
        let session = (source as? LiveFeatureData)?.session
        loadedSession = nil
        users = []
        roles = []
        libraries = []
        state = .loading
        do {
            switch page {
            case .users:
                let loaded = try await source.users()
                guard isCurrent(), ticket == revision else { return }
                users = loaded
            case .roles:
                let loaded = try await source.roles()
                guard isCurrent(), ticket == revision else { return }
                roles = loaded
            case .libraries:
                let loaded = try await source.libraries()
                guard isCurrent(), ticket == revision else { return }
                libraries = loaded
            case .security:
                break
            }
            loadedSession = session
            state = .loaded
            if notice?.isError == true { notice = nil }
        } catch is CancellationError {
            guard isCurrent(), ticket == revision else { return }
            if state == .loading { state = .idle }
        } catch {
            guard isCurrent(), ticket == revision else { return }
            state = .failed
            notice = AccountPageNotice(unavailable: "Could not load \(page.settingsTitle.lowercased()). Pull to refresh.")
        }
    }

    /// Capture the generation that produced this row at selection time.
    /// SwiftUI may not present the sheet until a different login is ready.
    func editor(_ target: ManagementTarget, browser: CatalogBrowser? = nil) -> ManagementForm? {
        guard state == .loaded, isCurrent(), let source = source as? LiveFeatureData,
              let session = loadedSession, session.fullAccess, source.session == session else { return nil }
        switch (page, target) {
        case (.users, .user(let id)):
            if let id, !users.contains(where: { $0.id == id }) { return nil }
        case (.libraries, .library(let id)):
            if let id, !libraries.contains(where: { $0.id == id }) { return nil }
        case (.libraries, .personalLibrary(let id)):
            guard let browser, browser.belongs(to: source), let folder = browser.managed.first(where: { $0.id == id }),
                  browser.manage(folder) else { return nil }
        case (.security, .security): break
        default: return nil
        }
        return ManagementForm(source: source, session: session, target: target)
    }

    /// Android `permissionLabel`: "users:manage_roles" reads "Users manage roles".
    public static func permissionLabel(_ name: String) -> String {
        if name == "users:share_with" { return "Share with specific users" }
        let spaced = name.replacingOccurrences(of: ":", with: " ").replacingOccurrences(of: "_", with: " ")
        return spaced.prefix(1).uppercased() + spaced.dropFirst()
    }

    static func userDetail(_ user: AdministrationUser) -> String {
        let roles = user.roles.isEmpty ? "No roles" : user.roles.joined(separator: ", ")
        return "@\(user.username) · \(roles)" + (user.isActive ? "" : " · Inactive")
    }

    static func userTitle(_ user: AdministrationUser) -> String {
        user.displayName.trimmingCharacters(in: .whitespaces).isEmpty ? user.username : user.displayName
    }

    static func libraryDetail(_ library: AdministrationLibrary) -> String {
        "\(library.kind) · \(library.enabled ? "Enabled" : "Disabled")"
    }
}
