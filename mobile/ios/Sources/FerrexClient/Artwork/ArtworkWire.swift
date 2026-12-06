import Foundation
import FlatBuffers
import FerrexFoundation

/// The image manifest's FlatBuffers wire, read natively from the shared schema
/// (mobile/shared/schemas/image.fbs) through the checked-in generated Swift.
/// The answer is verified against its one root table, inside its byte budget,
/// before any field is read. Request shape follows Android's `ImageFlatBuffers`.
/// The schema's categories carry no size: sized backdrops take the JSON leg
/// (`ArtworkSizedWire`).
enum ArtworkWire {
    static let manifestPath = "api/v1/images/manifest"
    /// The most keys one manifest request names.
    static let batchLimit = 64

    static func blobPath(_ token: String) -> String { "api/v1/images/blob/" + token }

    /// `ImageManifestRequest` for `keys`, in order. A key with a backdrop tier
    /// is left out: this wire cannot name it.
    static func manifestRequest(_ keys: [ArtworkKey]) -> Data {
        var builder = FlatBufferBuilder(initialSize: Int32(64 + keys.count * 48))
        var queries: [Offset] = []
        for key in keys {
            guard key.backdropSize == nil, let iid = LibraryIdentity.flatBufferUuid(key.iid),
                  let category = ferrex_common_ImageCategory(rawValue: key.category.wireValue) else { continue }
            queries.append(ferrex_image_ImageQuery.createImageQuery(&builder, iid: iid, category: category))
        }
        let vector = builder.createVector(ofOffsets: queries)
        let root = ferrex_image_ImageManifestRequest.createImageManifestRequest(&builder, queriesVectorOffset: vector)
        builder.finish(offset: root)
        return Data(builder.sizedByteArray)
    }

    /// The statuses a verified `ImageManifestResponse` gives the requested keys.
    ///
    /// - Entries are matched by (image id, category); entries for anything not
    ///   asked for, or of a category this client does not know, are ignored, and
    ///   the first entry for a key wins.
    /// - The generated accessors read an unknown status byte as Ready and an
    ///   unknown category as Poster, so both are read raw: an unknown status is
    ///   a failure, never a Ready.
    /// - A Ready entry needs a valid token; one without is a failure (Android).
    /// - Requested keys the answer does not mention are absent from the result.
    static func manifest(_ data: Data, requested: [ArtworkKey], budget: Int) throws -> [ArtworkKey: ArtworkManifestStatus] {
        guard data.count >= 8, data.count <= budget else {
            throw data.count > budget ? ArtworkFailure.oversized(bytes: data.count, budget: budget)
                : ArtworkFailure.invalid("Image manifest is empty")
        }
        var buffer = alignedBuffer(data)
        let response: ferrex_image_ImageManifestResponse
        do {
            response = try getCheckedRoot(byteBuffer: &buffer, options: verifierOptions(budget))
        } catch {
            throw ArtworkFailure.invalid("Image manifest failed FlatBuffers verification")
        }
        let raw: RawManifestTable = getRoot(byteBuffer: &buffer)
        let rawEntries: FlatbufferVector<RawManifestTable> = raw.table.vector(at: RawManifestTable.manifestEntries, byteSize: 4)
        guard rawEntries.count == response.entries.count else { throw ArtworkFailure.invalid("Image manifest is inconsistent") }
        let wanted = Set(requested)
        var statuses: [ArtworkKey: ArtworkManifestStatus] = [:]
        for (index, entry) in response.entries.enumerated() {
            let fields = rawEntries[index]
            guard let category = ArtworkCategory(wireValue: fields.int8(at: RawManifestTable.entryCategory) ?? 0),
                  let key = ArtworkKey(iid: entry.iid.canonical, category: category),
                  wanted.contains(key), statuses[key] == nil else { continue }
            switch fields.int8(at: RawManifestTable.entryStatus) ?? ferrex_image_ImageStatus.ready.rawValue {
            case ferrex_image_ImageStatus.ready.rawValue:
                if let token = entry.tokenSegmentArray.map({ String(decoding: $0, as: UTF8.self) }), ArtworkToken.isValid(token) {
                    statuses[key] = .ready(token: token)
                } else {
                    statuses[key] = .failed(reason: "Ready manifest entry did not include a valid blob token")
                }
            case ferrex_image_ImageStatus.pending.rawValue:
                statuses[key] = .pending(retryAfterMilliseconds: entry.retryAfterMillis)
            case ferrex_image_ImageStatus.failed.rawValue:
                let reason = LibraryWire.text(entry.failureReasonSegmentArray)?.trimmingCharacters(in: .whitespacesAndNewlines)
                statuses[key] = .failed(reason: reason.flatMap { $0.isEmpty ? nil : $0 } ?? "Image is not available")
            case let other:
                statuses[key] = .failed(reason: "Unknown image manifest status \(other)")
            }
        }
        return statuses
    }

    /// Verifier bounds that scale with the budget.
    static func verifierOptions(_ budget: Int) -> VerifierOptions {
        VerifierOptions(maxDepth: 16, maxTableCount: UOffset(max(budget / 16, 1_024)),
                        maxApparentSize: UOffset(min(budget * 4, Int(Int32.max))))
    }

    /// The verifier checks alignment against the real address, so small or
    /// offset `Data` is copied into an aligned array (as library sync does).
    private static func alignedBuffer(_ data: Data) -> ByteBuffer {
        var aligned = false
        if data.count >= 64 {
            aligned = data.withUnsafeBytes { (raw: UnsafeRawBufferPointer) -> Bool in
                guard let base = raw.baseAddress else { return false }
                return Int(bitPattern: base) % 16 == 0
            }
        }
        return aligned ? ByteBuffer(data: data) : ByteBuffer(bytes: Array(data))
    }
}

/// A table read by vtable slot, for the enum bytes the generated accessors
/// cannot give as sent. Only read after the same buffer verified against its
/// generated root.
private struct RawManifestTable: FlatBufferTable {
    /// `ImageManifestResponse.entries` (field 0).
    static let manifestEntries: Int32 = 4
    /// `ImageManifestEntry.status` (field 1) and `.category` (field 3).
    static let entryStatus: Int32 = 6
    static let entryCategory: Int32 = 10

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
