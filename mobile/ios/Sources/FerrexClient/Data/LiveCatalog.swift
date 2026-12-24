import Foundation
import FerrexConnectFfi
import FerrexFoundation

extension LiveClientData {
    /// A catalog exchange is tied to one verified access interval. A later
    /// login with identical IDs cannot publish this completion.
    func catalog(_ call: CatalogRequestHandle, in session: FeatureSession,
                 changesAccess: Bool = false) async throws -> CatalogResult {
        try requireCurrent(session)
        let dispatch = try call.request(current: session.grant)
        var request = try dispatch.request.native(content: true)
        request.headers[dispatch.versionHeader] = dispatch.version
        if changesAccess {
            guard !dispatch.request.readOnly, session.fullAccess else { throw FeatureRequestError.Invalid }
            request.evidence.insert(.accessMutation)
        }
        let response = try await send(request)
        try requireCurrent(session)
        if response.status == 426 || (request.method == .get && response.status == 404) {
            throw NativeRequestError.http(status: 426)
        }
        try response.requireSuccess()
        guard response.header(dispatch.versionHeader) == dispatch.version else {
            throw NativeRequestError.http(status: 426)
        }
        let answer = ClientCoreAnswer(response)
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

    func recheckCatalogAccess(_ session: FeatureSession) {
        guard featureSession == session, let verifiedIdentity else { return }
        writeOwner?.recheckAccess(for: verifiedIdentity)
    }
}

struct CatalogChunk: Sendable {
    let bytes: Data
    let length: Int64
    let type: String
}

/// Synchronous participation in the same authority as ordinary playback.
/// The connection still checks the verified feature session around every read.
@MainActor
protocol CatalogMediaOwner: AnyObject {
    func bindCatalogMedia(_ proposed: NativeMediaSession, for identity: NativeSessionIdentity,
                          until deadline: UInt64, video: Bool) throws
    func activateCatalogAudio(_ current: NativeMediaSession) -> Bool
    func endCatalogMedia(_ current: NativeMediaSession)
}

extension NativeAuthorityOwner: CatalogMediaOwner {}

/// One account's verified login and authorized transport. AVFoundation and
/// image views receive bounded data, never a server URL or bearer.
@MainActor
struct CatalogConnection {
    let data: LiveClientData
    let session: FeatureSession
    let mediaOwner: (any CatalogMediaOwner)?
    let version: String
    let versionHeader: String
    var grant: FeatureGrant { session.grant }

    init(data: LiveClientData, session: FeatureSession) throws {
        try self.init(data: data, session: session, mediaOwner: data.writeOwner)
    }

    init(data: LiveClientData, session: FeatureSession, mediaOwner: (any CatalogMediaOwner)?) throws {
        try data.requireCurrent(session)
        self.mediaOwner = mediaOwner
        let dispatch = try CatalogRequestHandle.directory(grant: session.grant).request(current: session.grant)
        self.data = data
        self.session = session
        version = dispatch.version
        versionHeader = dispatch.versionHeader
    }

    func send(_ request: CatalogRequestHandle, changesAccess: Bool = false) async throws -> CatalogResult {
        try await data.catalog(request, in: session, changesAccess: changesAccess)
    }

    private func bytes(_ path: String, headers: [String: String], limit: Int) async throws -> NativeResponse {
        try data.requireCurrent(session)
        guard path.hasPrefix("/api/v1/catalog/") else { throw NativeRequestError.invalidPath }
        var request = NativeRequest(path: String(path.dropFirst()), headers: headers,
            accept: .mediaType("*/*"), evidence: .accessRefusal, maximumResponseBytes: limit)
        request.headers[versionHeader] = version
        request.headers["Accept-Encoding"] = "identity"
        let answer = try await data.send(request)
        try data.requireCurrent(session)
        try answer.requireSuccess()
        guard answer.body.count <= limit, answer.header(versionHeader) == version,
              (answer.header("Content-Encoding") ?? "identity").lowercased() == "identity" else {
            throw NativeRequestError.undecodable
        }
        return answer
    }

    func cover(_ title: CatalogTitle, directory: CatalogSessionHandle) async throws -> Data {
        let path = try directory.cover(title: title, current: grant)
        let response = try await bytes(path, headers: [:], limit: 8 * 1024 * 1024)
        guard response.status == 200, response.header("Content-Type") == "image/jpeg" else {
            throw NativeRequestError.undecodable
        }
        return response.body
    }

    func chunk(_ plan: CatalogPlanHandle, part: String, first: Int64, last: Int64) async throws -> CatalogChunk {
        guard first >= 0, last >= first, last - first < 1024 * 1024 else { throw NativeRequestError.invalidPath }
        let lease = try plan.resource(current: grant, part: part, nowMs: Int64(Date().timeIntervalSince1970 * 1000))
        let range = "bytes=\(first)-\(last)"
        let response = try await bytes(lease.path, headers: [lease.leaseHeader: lease.leaseValue, "Range": range],
                                       limit: Int(last - first) + 1)
        guard lease.expiresMs > Int64(Date().timeIntervalSince1970 * 1000),
              let type = response.header("Content-Type"), let bounds = response.header("Content-Range") else {
            throw NativeRequestError.stale
        }
        let length = try catalogRange(first: UInt64(first), last: UInt64(last), status: UInt16(clamping: response.status),
                                      version: version, contentRange: bounds, mediaType: type, count: UInt64(response.body.count))
        return CatalogChunk(bytes: response.body, length: Int64(length), type: type)
    }
}
