import Foundation
import FerrexConnectFfi
import FerrexFoundation

extension LiveClientData {
    /// A catalog exchange is tied to one verified access interval. A later
    /// login with identical IDs cannot publish this completion.
    func catalog(_ call: CatalogRequestHandle, in session: FeatureSession) async throws -> CatalogResult {
        try requireCurrent(session)
        let dispatch = try call.request(current: session.grant)
        var request = try dispatch.request.native(content: true)
        request.headers[dispatch.versionHeader] = dispatch.version
        let answer = ClientCoreAnswer(try await send(request))
        try requireCurrent(session)
        let result = try await Task.detached(priority: .userInitiated) {
            try call.decode(current: session.grant, nowMs: Int64(Date().timeIntervalSince1970 * 1000),
                            status: answer.status, retryAfter: answer.retryAfter, body: answer.body)
        }.value
        try requireCurrent(session)
        return result
    }

    func catalogDirectory(in session: FeatureSession) async throws -> CatalogSessionHandle {
        let request = try CatalogRequestHandle.directory(grant: session.grant)
        let reply = try await catalog(request, in: session)
        guard case .directory(let directory) = reply.value else { throw NativeRequestError.undecodable }
        return directory
    }
}
