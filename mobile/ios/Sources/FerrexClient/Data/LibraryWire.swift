import Foundation
import FlatBuffers
import FerrexFoundation

// Library sync's FlatBuffers wire (LIB-02), read natively from the shared
// schemas (mobile/shared/schemas: library, media, details, ids, common) through
// the checked-in generated Swift. Every answer is verified against its
// endpoint's one root table, inside that endpoint's byte budget, before any
// field is read. Request shapes follow Android's `LibraryFlatBuffers` and
// `OkHttpLibrarySyncTransport` exactly.

/// A library's content kind as the server sent it.
enum LibraryKind: Hashable, Sendable {
    case movies, series
    /// A kind this client does not know (a newer server's): never synced, never browsed.
    case unknown
}

/// One permitted library (Android `LibraryInfo`). `id` is a canonical lowercase UUID.
struct LibraryInfo: Hashable, Sendable {
    let id: String
    let name: String
    let kind: LibraryKind
}

/// The server's diff of a movie library against the client's cached batch versions.
struct MovieBatchSyncPlan: Hashable, Sendable {
    let staleBatchIds: [UInt32]
    let deletedBatchIds: [UInt32]
    let serverVersions: [UInt32: UInt64]
}

/// The server's diff of a series library against the client's cached bundle versions.
struct SeriesBundleSyncPlan: Hashable, Sendable {
    let staleSeriesIds: [String]
    let deletedSeriesIds: [String]
    let serverVersions: [String: UInt64]
}

/// Why an answer or a cached payload was refused.
enum LibraryWireError: Error, Hashable, Sendable {
    /// Smaller than any FlatBuffer, or larger than the endpoint's budget.
    case outsideBudget(bytes: Int, budget: Int)
    /// The verifier refused the buffer against the endpoint's root table.
    case unverifiable(String)
    /// It verified, but does not hold what was asked for.
    case mismatch(String)

    var message: String {
        switch self {
        case .outsideBudget(let bytes, let budget):
            "Library payload of \(bytes) bytes is outside its \(budget)-byte budget"
        case .unverifiable(let reason):
            "Library payload failed FlatBuffers verification: \(reason)"
        case .mismatch(let reason):
            reason
        }
    }
}

/// One FlatBuffers endpoint: its request, the one root table it answers with,
/// and the largest answer read. A larger answer is refused unread.
struct LibraryEndpoint: Hashable, Sendable {
    enum Root: Hashable, Sendable {
        case libraryList, batchSyncResponse, batchFetchResponse, seriesBundleSyncResponse, seriesBundleFetchResponse
    }

    let method: NativeRequest.Method
    let path: String
    let root: Root
    let budget: Int

    static let mebibyte = 1 << 20

    /// `GET /api/v1/libraries`: metadata only; movie and series media come from the archives.
    static func libraries() -> LibraryEndpoint {
        LibraryEndpoint(method: .get, path: "api/v1/libraries", root: .libraryList, budget: 4 * mebibyte)
    }

    static func movieBatchesSync(_ library: String) -> LibraryEndpoint {
        LibraryEndpoint(method: .post, path: "api/v1/libraries/\(library)/movie-batches:sync",
                        root: .batchSyncResponse, budget: 8 * mebibyte)
    }

    /// One batch per request, as Android fetches them; the seam refuses more than 32 MiB anyway.
    static func movieBatchesFetch(_ library: String) -> LibraryEndpoint {
        LibraryEndpoint(method: .post, path: "api/v1/libraries/\(library)/movie-batches:fetch",
                        root: .batchFetchResponse, budget: 32 * mebibyte)
    }

    static func seriesBundlesSync(_ library: String) -> LibraryEndpoint {
        LibraryEndpoint(method: .post, path: "api/v1/libraries/\(library)/series-bundles:sync",
                        root: .seriesBundleSyncResponse, budget: 8 * mebibyte)
    }

    /// At most `LibraryRepository.seriesBundleFetchChunkSize` bundles per request.
    static func seriesBundlesFetch(_ library: String) -> LibraryEndpoint {
        LibraryEndpoint(method: .post, path: "api/v1/libraries/\(library)/series-bundles:fetch",
                        root: .seriesBundleFetchResponse, budget: 32 * mebibyte)
    }

    /// The request through the session's seam: FlatBuffers both ways, and a
    /// 403 counts as an access refusal (these are content reads).
    func request(body: Data? = nil) -> NativeRequest {
        NativeRequest(method, path: path, body: body.map { .flatBuffers($0) }, accept: .flatBuffers,
                      evidence: [.reachability, .accessRefusal])
    }

    /// Verifier bounds that scale with the budget: no answer inside it may
    /// expand (through shared offsets) into more tables or bytes than these.
    var verifierOptions: VerifierOptions {
        VerifierOptions(maxDepth: 32, maxTableCount: UOffset(max(budget / 16, 1_024)),
                        maxApparentSize: UOffset(min(budget * 4, Int(Int32.max))))
    }
}

/// Checked reads and request builders for the library family.
enum LibraryWire {
    // MARK: Requests

    /// `BatchSyncRequest`: every cached batch version, in batch order.
    static func batchSyncRequest(_ cached: [UInt32: UInt64]) -> Data {
        var builder = FlatBufferBuilder(initialSize: Int32(64 + cached.count * 16))
        var offsets: [Offset] = []
        for (batchId, version) in cached.sorted(by: { $0.key < $1.key }) {
            offsets.append(ferrex_library_BatchVersion.createBatchVersion(&builder, batchId: batchId, version: version))
        }
        let vector = builder.createVector(ofOffsets: offsets)
        let root = ferrex_library_BatchSyncRequest.createBatchSyncRequest(&builder, cachedVersionsVectorOffset: vector)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    /// `BatchFetchRequest` for the given batches, in the given order.
    static func batchFetchRequest(_ batchIds: [UInt32]) -> Data {
        var builder = FlatBufferBuilder(initialSize: Int32(64 + batchIds.count * 4))
        let vector = builder.createVector(batchIds)
        let root = ferrex_library_BatchFetchRequest.createBatchFetchRequest(&builder, batchIdsVectorOffset: vector)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    /// `SeriesBundleSyncRequest`: every cached bundle version in id order; an id
    /// that is not a UUID is left out, as Android does.
    static func seriesBundleSyncRequest(_ cached: [String: UInt64]) -> Data {
        var builder = FlatBufferBuilder(initialSize: Int32(64 + cached.count * 32))
        var offsets: [Offset] = []
        for (seriesId, version) in cached.sorted(by: { $0.key < $1.key }) {
            guard let uuid = LibraryIdentity.flatBufferUuid(seriesId) else { continue }
            offsets.append(ferrex_library_SeriesBundleVersion.createSeriesBundleVersion(&builder, seriesId: uuid,
                                                                                        version: version))
        }
        let vector = builder.createVector(ofOffsets: offsets)
        let root = ferrex_library_SeriesBundleSyncRequest.createSeriesBundleSyncRequest(
            &builder, cachedVersionsVectorOffset: vector)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    /// `SeriesBundleFetchRequest` for the given series, in the given order.
    static func seriesBundleFetchRequest(_ seriesIds: [String]) -> Data {
        let uuids = seriesIds.compactMap(LibraryIdentity.flatBufferUuid)
        var builder = FlatBufferBuilder(initialSize: Int32(64 + uuids.count * 16))
        let vector = builder.createVector(ofStructs: uuids)
        let root = ferrex_library_SeriesBundleFetchRequest.createSeriesBundleFetchRequest(
            &builder, seriesIdsVectorOffset: vector)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    // MARK: Answers

    /// The libraries in the server's order. The kind is read as the byte the
    /// server sent: the generated accessor turns an unknown kind into Movies.
    static func libraries(_ data: Data) throws -> [LibraryInfo] {
        var buffer = try checkedBuffer(data, .libraries())
        let list: ferrex_library_LibraryList = try checkedRoot(&buffer, .libraries())
        let raw: RawTable = getRoot(byteBuffer: &buffer)
        let kinds: FlatbufferVector<RawTable> = raw.table.vector(at: RawTable.libraryListItems, byteSize: 4)
        guard kinds.count == list.items.count else { throw LibraryWireError.mismatch("Library list is inconsistent") }
        var libraries: [LibraryInfo] = []
        for (index, library) in list.items.enumerated() {
            let kind: LibraryKind = switch kinds[index].int8(at: RawTable.libraryType) ?? 0 {
            case ferrex_common_LibraryType.movies.rawValue: .movies
            case ferrex_common_LibraryType.series.rawValue: .series
            default: .unknown
            }
            guard let name = text(library.nameSegmentArray) else {
                throw LibraryWireError.mismatch("Library \(library.id.canonical) has no name")
            }
            libraries.append(LibraryInfo(id: library.id.canonical, name: name, kind: kind))
        }
        return libraries
    }

    /// A verified string field's text. The verifier checks a string's bounds
    /// and terminator but not its UTF-8, and the generated accessor of a
    /// required string is force-unwrapped yet nil for invalid UTF-8, so text
    /// is decoded from its bytes, with invalid sequences replaced.
    static func text(_ bytes: [UInt8]?) -> String? {
        bytes.map { String(decoding: $0, as: UTF8.self) }
    }

    static func movieBatchSyncPlan(_ data: Data, library: String) throws -> MovieBatchSyncPlan {
        let endpoint = LibraryEndpoint.movieBatchesSync(library)
        var buffer = try checkedBuffer(data, endpoint)
        let response: ferrex_library_BatchSyncResponse = try checkedRoot(&buffer, endpoint)
        var versions: [UInt32: UInt64] = [:]
        for entry in response.serverVersions { versions[entry.batchId] = entry.version }
        return MovieBatchSyncPlan(staleBatchIds: Array(response.staleBatchIds),
                                  deletedBatchIds: Array(response.deletedBatchIds), serverVersions: versions)
    }

    static func seriesBundleSyncPlan(_ data: Data, library: String) throws -> SeriesBundleSyncPlan {
        let endpoint = LibraryEndpoint.seriesBundlesSync(library)
        var buffer = try checkedBuffer(data, endpoint)
        let response: ferrex_library_SeriesBundleSyncResponse = try checkedRoot(&buffer, endpoint)
        var versions: [String: UInt64] = [:]
        for entry in response.serverVersions { versions[entry.seriesId.canonical] = entry.version }
        return SeriesBundleSyncPlan(staleSeriesIds: response.staleSeriesIds.map(\.canonical),
                                    deletedSeriesIds: response.deletedSeriesIds.map(\.canonical),
                                    serverVersions: versions)
    }

    /// The batches of a `BatchFetchResponse`, fetched now or read back from the
    /// cache. With `batchId`, only that batch, which must be present.
    static func movieBatches(_ data: Data, library: String, expecting batchId: UInt32? = nil) throws -> [ParsedMovieBatch] {
        let endpoint = LibraryEndpoint.movieBatchesFetch(library)
        var buffer = try checkedBuffer(data, endpoint)
        let response: ferrex_library_BatchFetchResponse = try checkedRoot(&buffer, endpoint)
        var batches = response.batches.map(ParsedMovieBatch.init)
        guard !batches.isEmpty else { throw LibraryWireError.mismatch("BatchFetchResponse did not contain batches") }
        if let batchId {
            batches = batches.filter { $0.batchId == batchId }
            guard !batches.isEmpty else {
                throw LibraryWireError.mismatch("Movie batch payload did not contain expected batch \(batchId)")
            }
        }
        return batches
    }

    /// The bundles of a `SeriesBundleFetchResponse`. With `expected`, every one
    /// of those series must be present and only they are returned.
    static func seriesBundles(_ data: Data, library: String, expecting expected: Set<String>? = nil) throws -> [ParsedSeriesBundle] {
        let endpoint = LibraryEndpoint.seriesBundlesFetch(library)
        var buffer = try checkedBuffer(data, endpoint)
        let response: ferrex_library_SeriesBundleFetchResponse = try checkedRoot(&buffer, endpoint)
        var bundles = response.bundles.map(ParsedSeriesBundle.init)
        guard !bundles.isEmpty else { throw LibraryWireError.mismatch("SeriesBundleFetchResponse did not contain bundles") }
        if let expected {
            bundles = bundles.filter { expected.contains($0.seriesId) }
            let missing = expected.subtracting(bundles.map(\.seriesId))
            guard missing.isEmpty else {
                throw LibraryWireError.mismatch("Series bundle payload did not contain expected series "
                                                + missing.sorted().joined(separator: ","))
            }
        }
        return bundles
    }

    /// A fetched chunk must hold exactly the requested series, once each
    /// (Android `validateFetchedSeriesBundles`). Returned in series order.
    static func requestedSeriesBundles(_ data: Data, library: String, requested: [String]) throws -> [ParsedSeriesBundle] {
        let wanted = Set(requested)
        guard !wanted.isEmpty else { throw LibraryWireError.mismatch("Series bundle fetch requested no bundle IDs") }
        let bundles = try seriesBundles(data, library: library)
        let returned = bundles.map(\.seriesId)
        guard Set(returned).count == returned.count else {
            throw LibraryWireError.mismatch("Series bundle response contained duplicate bundle IDs")
        }
        let missing = wanted.subtracting(returned)
        let unexpected = Set(returned).subtracting(wanted)
        guard missing.isEmpty, unexpected.isEmpty else {
            var message = "Series bundle response did not match requested IDs"
            if !missing.isEmpty { message += "; missing=" + missing.sorted().joined(separator: ",") }
            if !unexpected.isEmpty { message += "; unexpected=" + unexpected.sorted().joined(separator: ",") }
            throw LibraryWireError.mismatch(message)
        }
        return bundles.sorted { $0.seriesId < $1.seriesId }
    }

    // MARK: Verification

    /// A buffer the verifier can check: inside the budget, and at an address
    /// the verifier accepts. The verifier checks alignment against the real
    /// address, so small or offset `Data` is copied into an aligned array.
    static func checkedBuffer(_ data: Data, _ endpoint: LibraryEndpoint) throws -> ByteBuffer {
        guard data.count >= 8, data.count <= endpoint.budget else {
            throw LibraryWireError.outsideBudget(bytes: data.count, budget: endpoint.budget)
        }
        var aligned = false
        if data.count >= 64 {
            aligned = data.withUnsafeBytes { (raw: UnsafeRawBufferPointer) -> Bool in
                guard let base = raw.baseAddress else { return false }
                return Int(bitPattern: base) % 16 == 0
            }
        }
        return aligned ? ByteBuffer(data: data) : ByteBuffer(bytes: Array(data))
    }

    static func checkedRoot<Root: FlatBufferTable & Verifiable>(_ buffer: inout ByteBuffer,
                                                                 _ endpoint: LibraryEndpoint) throws -> Root {
        do { return try getCheckedRoot(byteBuffer: &buffer, options: endpoint.verifierOptions) }
        catch { throw LibraryWireError.unverifiable(String(describing: error)) }
    }
}

/// A batch inside a verified `BatchFetchResponse`.
struct ParsedMovieBatch {
    let batchId: UInt32
    let version: UInt64
    let data: ferrex_library_MediaBatchData
    let itemCount: Int

    init(_ data: ferrex_library_MediaBatchData) {
        batchId = data.batchId
        version = data.version
        self.data = data
        itemCount = data.items.count
    }
}

/// A bundle inside a verified `SeriesBundleFetchResponse`.
struct ParsedSeriesBundle {
    let seriesId: String
    let version: UInt64
    let data: ferrex_library_SeriesBundleData
    let itemCount: Int

    init(_ data: ferrex_library_SeriesBundleData) {
        seriesId = data.seriesId.canonical
        version = data.version
        self.data = data
        itemCount = data.items.count
    }
}

/// Media identities as Rust and the shared navigation keys spell them.
enum LibraryIdentity {
    /// The canonical lowercase spelling, or nil for anything that is not a UUID.
    static func canonical(_ text: String) -> String? {
        UUID(uuidString: text.trimmingCharacters(in: .whitespaces)).map { $0.uuidString.lowercased() }
    }

    /// The schema's 16 raw RFC 4122 bytes (uuid::Uuid byte order).
    static func flatBufferUuid(_ text: String) -> ferrex_ids_Uuid? {
        guard let uuid = UUID(uuidString: text.trimmingCharacters(in: .whitespaces))?.uuid else { return nil }
        return ferrex_ids_Uuid(b0: uuid.0, b1: uuid.1, b2: uuid.2, b3: uuid.3, b4: uuid.4, b5: uuid.5, b6: uuid.6,
                               b7: uuid.7, b8: uuid.8, b9: uuid.9, b10: uuid.10, b11: uuid.11, b12: uuid.12,
                               b13: uuid.13, b14: uuid.14, b15: uuid.15)
    }
}

extension ferrex_ids_Uuid {
    /// The canonical lowercase spelling of these 16 bytes.
    var canonical: String {
        UUID(uuid: (b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15)).uuidString.lowercased()
    }
}

/// A table read by vtable slot, for the value the generated accessors cannot
/// give as sent (an enum byte outside the schema). Only read after the same
/// buffer verified against its generated root.
private struct RawTable: FlatBufferTable {
    /// `LibraryList.items` (field 0) and `Library.library_type` (field 2).
    static let libraryListItems: Int32 = 4
    static let libraryType: Int32 = 8

    let table: Table
    var __buffer: ByteBuffer! { table.bb }

    init(_ bb: ByteBuffer, o: Int32) {
        table = Table(bb: bb, position: o)
    }

    func int8(at slot: Int32) -> Int8? {
        let offset = table.offset(slot)
        return offset == 0 ? nil : table.readBuffer(of: Int8.self, at: offset)
    }
}
