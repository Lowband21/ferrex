import Foundation
import FerrexConnectFfi

public extension FeatureRequest {
    /// The session owner still validates the path, sets credentials and
    /// applies its hard byte cap. Admin refusals are not content evidence.
    func native(content: Bool) throws -> NativeRequest {
        guard path.hasPrefix("/api/v1/") else { throw NativeRequestError.invalidPath }
        let verb: NativeRequest.Method = switch method {
        case .get: .get
        case .post: .post
        case .put: .put
        case .patch: .patch
        case .delete: .delete
        }
        var native = NativeRequest(verb, path: String(path.dropFirst()),
                                   query: query.map { NativeRequest.QueryItem($0.name, $0.value) },
                                   body: body.map(NativeRequest.Body.json),
                                   evidence: content ? [.reachability, .accessRefusal] : [.reachability],
                                   maximumResponseBytes: Int(maximumBytes))
        // POST also carries searches, previews and reference reads. Only
        // the shared operation can tell whether it has a side effect.
        native.replayAfterRefresh = readOnly
        return native
    }
}
