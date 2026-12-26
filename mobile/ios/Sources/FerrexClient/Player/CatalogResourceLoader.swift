@preconcurrency import AVFoundation
import Foundation
import FerrexFoundation
import FerrexConnectFfi
import UniformTypeIdentifiers

/// A single progressive resource with a synthetic URL. The delegate is always
/// scheduled on the main queue. The session performs each bounded read off it.
@MainActor
final class CatalogResourceLoader: NSObject, @preconcurrency AVAssetResourceLoaderDelegate {
    private let requireCurrent: @MainActor () throws -> Void
    private let read: @MainActor (Int64, Int64) async throws -> CatalogChunk
    private let length: Int64
    private let type: String
    private let identifier: String
    private var retired = false
    private var loads = [ObjectIdentifier: Task<Void, Never>]()
    let asset: AVURLAsset

    convenience init(connection: CatalogConnection, plan: CatalogPlanHandle, part: String, probe: CatalogChunk) throws {
        try self.init(probe: probe, requireCurrent: { try connection.data.requireCurrent(connection.session) },
                      read: { try await connection.chunk(plan, part: part, first: $0, last: $1) })
    }

    init(probe: CatalogChunk, requireCurrent: @escaping @MainActor () throws -> Void,
         read: @escaping @MainActor (Int64, Int64) async throws -> CatalogChunk) throws {
        guard probe.length > 0, let type = UTType(mimeType: probe.type),
              type.conforms(to: .movie) || type.conforms(to: .audio),
              let url = URL(string: "ferrex-catalog://current/\(UUID().uuidString)") else {
            throw FeatureRequestError.Unsupported
        }
        self.requireCurrent = requireCurrent
        self.read = read
        self.length = probe.length
        self.type = probe.type
        self.identifier = type.identifier
        let restrictions: AVAssetReferenceRestrictions = [
            .forbidCrossSiteReference, .forbidRemoteReferenceToLocal,
            .forbidLocalReferenceToRemote, .forbidLocalReferenceToLocal
        ]
        self.asset = AVURLAsset(url: url, options: [
            AVURLAssetReferenceRestrictionsKey: restrictions.rawValue,
        ])
        super.init()
        asset.resourceLoader.setDelegate(self, queue: .main)
    }

    func retire() {
        guard !retired else { return }
        retired = true
        asset.resourceLoader.setDelegate(nil, queue: nil)
        asset.cancelLoading()
        for task in loads.values { task.cancel() }
        loads.removeAll()
    }

    func resourceLoader(_ resourceLoader: AVAssetResourceLoader,
                        shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest) -> Bool {
        guard !retired, request.request.url == asset.url, loads.count < 16 else { return false }
        let key = ObjectIdentifier(request)
        loads[key] = Task { @MainActor [weak self] in
            guard let self else { return }
            defer { self.loads.removeValue(forKey: key) }
            do {
                try await self.provide(request)
                if !request.isCancelled && !Task.isCancelled { request.finishLoading() }
            } catch {
                if !request.isCancelled && !Task.isCancelled {
                    request.finishLoading(with: URLError(.resourceUnavailable))
                }
            }
        }
        return true
    }

    func resourceLoader(_ resourceLoader: AVAssetResourceLoader, didCancel request: AVAssetResourceLoadingRequest) {
        loads.removeValue(forKey: ObjectIdentifier(request))?.cancel()
    }

    private func provide(_ request: AVAssetResourceLoadingRequest) async throws {
        try requireCurrent()
        guard !retired, !request.isCancelled else { throw NativeRequestError.stale }
        if let info = request.contentInformationRequest {
            info.contentLength = length
            info.contentType = identifier
            info.isByteRangeAccessSupported = true
        }
        guard let data = request.dataRequest else { return }
        guard data.requestedOffset >= 0, data.requestedOffset <= length, data.requestedLength >= 0 else {
            throw NativeRequestError.invalidPath
        }
        let available = length - data.requestedOffset
        let end = data.requestedOffset + (data.requestsAllDataToEndOfResource
            ? available : min(available, Int64(data.requestedLength)))
        var cursor = max(data.currentOffset, data.requestedOffset)
        while cursor < end {
            let last = cursor + min(end - cursor, 512 * 1024) - 1
            let chunk = try await read(cursor, last)
            guard !retired, !request.isCancelled, chunk.type == type, chunk.length == length else {
                throw NativeRequestError.stale
            }
            data.respond(with: chunk.bytes)
            cursor = last + 1
        }
    }

    func check() async throws {
        let probe = try await read(0, 0)
        guard !retired, type == probe.type, length == probe.length else { throw NativeRequestError.stale }
    }
}
