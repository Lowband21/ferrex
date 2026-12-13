import Foundation
import FerrexConnectFfi

/// SwiftUI edits local fields. The original immutable UniFFI records stay
/// intact for review and comparison against the next authenticated read.
struct UserDraft {
    var displayName: String
    var email: String?
    var avatarUrl: String?
    var active: Bool

    var fields: UserFields {
        UserFields(displayName: displayName, email: email, avatarUrl: avatarUrl, active: active)
    }
}

struct LibraryDraft {
    var name = ""
    var kind: CatalogMediaKind = .movie
    var folders = ""
    var scanIntervalMinutes: UInt32 = 60
    var enabled = true
    var autoScan = true
    var watchForChanges = true
    var analyzeOnScan = false
    var maxRetryAttempts: UInt32 = 3
    var movieRefBatchSize: UInt32 = 250

    init() {}

    init(_ value: LibrarySettings) {
        name = value.name
        kind = value.kind
        folders = value.paths.joined(separator: "\n")
        scanIntervalMinutes = value.scanIntervalMinutes
        enabled = value.enabled
        autoScan = value.autoScan
        watchForChanges = value.watchForChanges
        analyzeOnScan = value.analyzeOnScan
        maxRetryAttempts = value.maxRetryAttempts
        movieRefBatchSize = value.movieRefBatchSize
    }

    var settings: LibrarySettings {
        let paths = folders.components(separatedBy: .newlines)
            .filter { !$0.isEmpty }
        return LibrarySettings(name: name, kind: kind, paths: paths, scanIntervalMinutes: scanIntervalMinutes,
                               enabled: enabled, autoScan: autoScan, watchForChanges: watchForChanges,
                               analyzeOnScan: analyzeOnScan, maxRetryAttempts: maxRetryAttempts,
                               movieRefBatchSize: movieRefBatchSize)
    }
}

struct PasswordDraft {
    var enforce: Bool
    var minLength: UInt16
    var requireUppercase: Bool
    var requireLowercase: Bool
    var requireNumber: Bool
    var requireSpecial: Bool

    init(_ value: PasswordRules) {
        enforce = value.enforce
        minLength = value.minLength
        requireUppercase = value.requireUppercase
        requireLowercase = value.requireLowercase
        requireNumber = value.requireNumber
        requireSpecial = value.requireSpecial
    }

    var rules: PasswordRules {
        PasswordRules(enforce: enforce, minLength: minLength, requireUppercase: requireUppercase,
                      requireLowercase: requireLowercase, requireNumber: requireNumber, requireSpecial: requireSpecial)
    }
}

struct PinDraft {
    var minLength: UInt16
    var maxLength: UInt16
    let requireNumeric: Bool
    var rejectRepeatedDigits: Bool
    var maxConsecutiveIdentical: UInt16
    var rejectSequentialDigits: Bool

    init(_ value: PinRules) {
        minLength = value.minLength
        maxLength = value.maxLength
        requireNumeric = value.requireNumeric
        rejectRepeatedDigits = value.rejectRepeatedDigits
        maxConsecutiveIdentical = value.maxConsecutiveIdentical
        rejectSequentialDigits = value.rejectSequentialDigits
    }

    var rules: PinRules {
        PinRules(minLength: minLength, maxLength: maxLength, requireNumeric: requireNumeric,
                 rejectRepeatedDigits: rejectRepeatedDigits, maxConsecutiveIdentical: maxConsecutiveIdentical,
                 rejectSequentialDigits: rejectSequentialDigits)
    }
}

struct TrustDraft {
    var rememberDeviceDefault: Bool
    var trustDurationDays: UInt16
    var pinMaxAttempts: UInt8
    var pinLockoutMinutes: UInt16
    let adminPinUnlockEnabled: Bool

    init(_ value: TrustRules) {
        rememberDeviceDefault = value.rememberDeviceDefault
        trustDurationDays = value.trustDurationDays
        pinMaxAttempts = value.pinMaxAttempts
        pinLockoutMinutes = value.pinLockoutMinutes
        adminPinUnlockEnabled = value.adminPinUnlockEnabled
    }

    var rules: TrustRules {
        TrustRules(rememberDeviceDefault: rememberDeviceDefault, trustDurationDays: trustDurationDays,
                   pinMaxAttempts: pinMaxAttempts, pinLockoutMinutes: pinLockoutMinutes,
                   adminPinUnlockEnabled: adminPinUnlockEnabled)
    }
}

struct SecurityDraft {
    var adminPasswordPolicy: PasswordDraft
    var userPasswordPolicy: PasswordDraft
    var pinPolicy: PinDraft
    var deviceTrustPolicy: TrustDraft

    init(_ value: SecurityRules) {
        adminPasswordPolicy = PasswordDraft(value.adminPasswordPolicy)
        userPasswordPolicy = PasswordDraft(value.userPasswordPolicy)
        pinPolicy = PinDraft(value.pinPolicy)
        deviceTrustPolicy = TrustDraft(value.deviceTrustPolicy)
    }

    var rules: SecurityRules {
        SecurityRules(adminPasswordPolicy: adminPasswordPolicy.rules, userPasswordPolicy: userPasswordPolicy.rules,
                      pinPolicy: pinPolicy.rules, deviceTrustPolicy: deviceTrustPolicy.rules)
    }
}
