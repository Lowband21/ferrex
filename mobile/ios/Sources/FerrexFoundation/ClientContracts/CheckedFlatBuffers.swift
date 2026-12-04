import Foundation
import FlatBuffers

/// Structural verification precedes access. Credential scope is also checked
/// semantically: flatc's convenience accessor maps unknown values to Full.
public enum CheckedFlatBuffers {
    public enum DecodeError: Error {
        case responseSize
        case unsupportedSessionScope
    }

    public static func authToken(_ data: Data) throws -> ferrex_auth_AuthToken {
        let value: ferrex_auth_AuthToken = try root(data)
        guard ferrex_auth_SessionScope(rawValue: value.scopeRawValue) != nil else {
            throw DecodeError.unsupportedSessionScope
        }
        return value
    }

    public static func deviceLogin(_ data: Data) throws -> ferrex_auth_DeviceLoginResponse {
        let value: ferrex_auth_DeviceLoginResponse = try root(data)
        guard ferrex_auth_SessionScope(rawValue: value.scopeRawValue) != nil else {
            throw DecodeError.unsupportedSessionScope
        }
        return value
    }

    private static func root<T: FlatBufferTable & Verifiable>(_ data: Data) throws -> T {
        // Authentication responses are small, independently of catalogue budgets.
        guard data.count >= 4, data.count <= 1_048_576 else { throw DecodeError.responseSize }
        var buffer = ByteBuffer(bytes: Array(data))
        return try getCheckedRoot(byteBuffer: &buffer)
    }
}
