/// Keep Swift's standard printing and recursive debug dumps from expanding
/// request fields. This does not change Codable or make arbitrary strings safe
/// to log. The recorder still accepts only reviewed event values.
public protocol SensitiveSessionValue: CustomStringConvertible, CustomReflectable {}

public extension SensitiveSessionValue {
    var description: String { "\(Self.self)(redacted)" }
    var customMirror: Mirror { Mirror(self, unlabeledChildren: [] as [Any]) }
}

// Passwords, tokens, account labels and the phone's private registration.
extension DeviceLoginWire: SensitiveSessionValue {}
extension NativeClientIdentity: SensitiveSessionValue {}
extension DeviceLoginWire.DeviceInfo: SensitiveSessionValue {}
extension RefreshWire: SensitiveSessionValue {}
extension CurrentUserWire: SensitiveSessionValue {}
extension NativeSessionCredential: SensitiveSessionValue {}
extension NativeSessionIdentity: SensitiveSessionValue {}
extension NativeAccessWire: SensitiveSessionValue {}
extension NativeAccessWire.Snapshot: SensitiveSessionValue {}
extension NativeAccessWire.Lease: SensitiveSessionValue {}
extension NativeSessionState: SensitiveSessionValue {}
extension NativeSessionFailure: SensitiveSessionValue {}
extension NativeDeviceGrant: SensitiveSessionValue {}

// Proofs, nonces, salts and one-use request handles.
extension NativePINProfile: SensitiveSessionValue {}
extension NativePINChallenge: SensitiveSessionValue {}
extension NativePINChallenge.Login: SensitiveSessionValue {}
extension NativePINAnswer: SensitiveSessionValue {}
extension NativeEnrollmentChallenge: SensitiveSessionValue {}
extension NativeEnrollmentStatus: SensitiveSessionValue {}
extension NativeEnrollmentStatus.Operation: SensitiveSessionValue {}
extension NativeEnrollmentReceipt: SensitiveSessionValue {}
extension TVReviewWire: SensitiveSessionValue {}
extension TVReviewWire.Device: SensitiveSessionValue {}
extension TVDecisionWire: SensitiveSessionValue {}
extension TVCapabilitiesWire: SensitiveSessionValue {}
extension TVStatusWire: SensitiveSessionValue {}
extension NativeTVApproval.Details: SensitiveSessionValue {}
extension NativeTVLink: SensitiveSessionValue {}
extension NativeTVCode: SensitiveSessionValue {}

// Even before an exchange, paths, query items and headers can contain
// personal library data or private connection information.
extension NativeContentLink: SensitiveSessionValue {}
extension NativeContentLink.Target: SensitiveSessionValue {}
extension NativeRequest: SensitiveSessionValue {}
extension NativeRequest.QueryItem: SensitiveSessionValue {}
extension NativePreparedRequest: SensitiveSessionValue {}
extension NativeResponse: SensitiveSessionValue {}
extension NativeWebSocketRequest: SensitiveSessionValue {}
extension NativeWebSocketMessage: SensitiveSessionValue {}
#if os(iOS)
extension NativeExchange: SensitiveSessionValue {}
extension NativeSessionGeneration: SensitiveSessionValue {}
#endif
