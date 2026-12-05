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
    func connect(input: String) async throws -> ConnectionProfile
    func mediaEndpoint(mediaID: UUID, lifetime: NativeResourceLifetime) throws -> NativeMediaEndpoint
    func request(path: String, query: [URLQueryItem], method: String, headers: [String: String], body: Data?) async throws -> (Data, Int)
}
extension DirectConnectionHost: NativeConnectionPort {}
#endif
