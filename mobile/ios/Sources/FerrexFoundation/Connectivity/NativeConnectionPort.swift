#if os(iOS)
import Foundation
import FerrexConnectFfi

/// Narrow native effect port. Production uses the retained direct bridge;
/// controlled responses in XCTest exercise the same composition/lifecycle.
@MainActor
protocol NativeConnectionPort: AnyObject {
    var profile: ConnectionProfile? { get }
    var beforeInvalidate: (@MainActor () -> Void)? { get set }
    func invalidate()
    func networkChanged()
    func connect(input: String) async throws -> ConnectionProfile
    /// Same dial for a remembered endpoint. Only the diagnostics label differs.
    func reconnect(input: String) async throws -> ConnectionProfile
    func mediaEndpoint(mediaID: UUID, lifetime: NativeResourceLifetime) throws -> NativeMediaEndpoint
    func request(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?) async throws -> (Data, Int)
    /// The product request seam's transport: the answer with its headers. An
    /// answer over `limit` bytes (at most `NativePreparedRequest.maximumBodyBytes`)
    /// is refused with `.tooLarge` before the rest of it is downloaded.
    func exchange(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?,
                  limit: Int) async throws -> NativeExchange
    func openWebSocket(path: String, query: [URLQueryItem], headers: [String: String], maximumMessageBytes: Int) throws -> URLSessionWebSocketTask
    func sendToTV(invite: String, progress: (@MainActor (TvSetupUpdate) -> Void)?) async throws -> TvSetupUpdate?
}

/// Controlled ports that only answer lifecycle requests need not model the
/// product seam: headers are empty, the limit is left to the owner's check of
/// the answer, and sockets and TV setup are unavailable.
extension NativeConnectionPort {
    func reconnect(input: String) async throws -> ConnectionProfile {
        try await connect(input: input)
    }

    func networkChanged() {}

    func exchange(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?,
                  limit: Int) async throws -> NativeExchange {
        let (data, status) = try await request(path: path, query: query, method: method, headers: headers, body: body)
        return NativeExchange(body: data, status: status, headers: [:])
    }
    func openWebSocket(path: String, query: [URLQueryItem], headers: [String: String], maximumMessageBytes: Int) throws -> URLSessionWebSocketTask {
        throw DirectConnectionHost.Failure.unavailable
    }
    func sendToTV(invite: String, progress: (@MainActor (TvSetupUpdate) -> Void)?) async throws -> TvSetupUpdate? {
        throw DirectConnectionHost.Failure.unavailable
    }
}
extension DirectConnectionHost: NativeConnectionPort {}
#endif
