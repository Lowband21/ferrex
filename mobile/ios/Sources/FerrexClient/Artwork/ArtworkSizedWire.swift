import Foundation

/// The image manifest's JSON leg, for sized backdrops (Android
/// `OkHttpImageManifestTransport.fetchSizedManifest`). The FlatBuffers schema's
/// categories carry no size, so a backdrop tier is asked for on the same route
/// (`POST /api/v1/images/manifest`) in JSON: the server's `ImageManifestRequest`
/// and `ImageManifestResponse` as serde writes them
/// (crates/ferrex-api-types/src/api/types/media.rs, `ImageSize` in ferrex-model).
///
///     {"requests": [{"iid": "<uuid>", "imz": {"Backdrop": "W780"}}]}
///     {"results": [{"iid": "<uuid>", "imz": {"Backdrop": "W780"},
///                   "status": {"Ready": {"token": "<64 hex digits>", "byte_len": 1234}}}]}
///
/// The other statuses are `{"Pending": {"retry_after_ms": 1000}}` and
/// `{"Missing": {"reason": "Image not found"}}`. The server answers every
/// request, in order, echoing its iid and tier.
enum ArtworkSizedWire {
    /// The request for `keys`' tiers, in order; a key without a tier is left out
    /// (the FlatBuffers leg reads it).
    static func request(_ keys: [ArtworkKey]) -> Data {
        let requests = keys.compactMap { key in
            key.backdropSize.map { SizedRequest.Item(iid: key.iid, imz: ["Backdrop": $0.wireName]) }
        }
        return (try? JSONEncoder().encode(SizedRequest(requests: requests))) ?? Data()
    }

    /// The statuses an answer gives the requested keys, by the FlatBuffers
    /// leg's rules (`ArtworkWire.manifest`):
    ///
    /// - Results are matched by image id and tier. A result for anything not
    ///   asked for (another tier, another image size or an unreadable `imz`) is
    ///   ignored, and the first result for a key wins.
    /// - A Ready result needs a valid token. A status that is not exactly one
    ///   of Ready, Pending (with a whole, non-negative delay) and Missing is a
    ///   failure, never a Ready.
    /// - Requested keys the answer does not mention are absent from the result.
    /// - An answer over `budget`, or one that is not an object with a `results`
    ///   array of objects, fails as a whole.
    static func manifest(_ data: Data, requested: [ArtworkKey], budget: Int) throws -> [ArtworkKey: ArtworkManifestStatus] {
        guard data.count <= budget else { throw ArtworkFailure.oversized(bytes: data.count, budget: budget) }
        let answer: SizedAnswer
        do {
            answer = try JSONDecoder().decode(SizedAnswer.self, from: data)
        } catch {
            throw ArtworkFailure.invalid("Image manifest is not a sized image manifest")
        }
        let wanted = Set(requested.filter { $0.backdropSize != nil })
        var statuses: [ArtworkKey: ArtworkManifestStatus] = [:]
        for result in answer.results {
            guard let iid = result.iid, let tier = result.tier.flatMap(ArtworkBackdropSize.init(wireName:)),
                  let key = ArtworkKey(iid: iid, category: .backdrop, backdropSize: tier),
                  wanted.contains(key), statuses[key] == nil else { continue }
            statuses[key] = result.status
        }
        return statuses
    }

    private struct SizedRequest: Encodable {
        struct Item: Encodable {
            let iid: String
            let imz: [String: String]
        }

        let requests: [Item]
    }

    private struct SizedAnswer: Decodable {
        let results: [SizedResult]
    }

    private struct SizedResult: Decodable {
        let iid: String?
        /// `imz.Backdrop`, when `imz` names a backdrop tier and nothing else.
        let tier: String?
        let status: ArtworkManifestStatus

        private enum CodingKeys: String, CodingKey {
            case iid, imz, status
        }

        init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            iid = try? container.decode(String.self, forKey: .iid)
            let imz = try? container.decode([String: String].self, forKey: .imz)
            tier = imz.flatMap { $0.count == 1 ? $0["Backdrop"] : nil }
            status = (try? container.decode(SizedStatus.self, forKey: .status))?.status
                ?? .failed(reason: "Unknown image manifest status")
        }
    }

    /// One serde enum value: an object with exactly one known case.
    private struct SizedStatus: Decodable {
        let status: ArtworkManifestStatus

        private struct Ready: Decodable { let token: String }
        private struct Pending: Decodable {
            let retryAfterMilliseconds: UInt64

            private enum CodingKeys: String, CodingKey {
                case retryAfterMilliseconds = "retry_after_ms"
            }
        }
        private struct Missing: Decodable { let reason: String }

        private struct Name: CodingKey {
            let stringValue: String
            var intValue: Int? { nil }
            init(stringValue: String) { self.stringValue = stringValue }
            init?(intValue: Int) { nil }
        }

        init(from decoder: any Decoder) throws {
            let container = try decoder.container(keyedBy: Name.self)
            guard container.allKeys.count == 1, let name = container.allKeys.first else {
                status = .failed(reason: "Unknown image manifest status")
                return
            }
            switch name.stringValue {
            case "Ready":
                if let token = try? container.decode(Ready.self, forKey: name).token, ArtworkToken.isValid(token) {
                    status = .ready(token: token)
                } else {
                    status = .failed(reason: "Ready manifest entry did not include a valid blob token")
                }
            case "Pending":
                if let delay = try? container.decode(Pending.self, forKey: name).retryAfterMilliseconds {
                    status = .pending(retryAfterMilliseconds: delay)
                } else {
                    status = .failed(reason: "Pending manifest entry did not include a valid delay")
                }
            case "Missing":
                let reason = (try? container.decode(Missing.self, forKey: name).reason)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                status = .failed(reason: reason.flatMap { $0.isEmpty ? nil : $0 } ?? "Image is not available")
            case let other:
                status = .failed(reason: "Unknown image manifest status \(other)")
            }
        }
    }
}
