import Foundation
import FerrexFoundation

/// Portable instructions contain catalogue IDs, file digests and timing only.
/// Names, local files, account IDs and server revisions live outside the file.
struct StoryManifest: Codable, Equatable, Sendable {
    static let maxBytes = 256 * 1024

    struct Work: Codable, Equatable {
        enum Kind: String, Codable { case movie, episode, unknown }
        let kind: Kind
        let tmdb_id: Int64?
        let series_tmdb_id: Int64?
        let season: UInt16?
        let episode: UInt16?

        var valid: Bool {
            switch kind {
            case .movie: (tmdb_id ?? 0) > 0 && series_tmdb_id == nil && season == nil && episode == nil
            case .episode: tmdb_id == nil && (series_tmdb_id ?? 0) > 0 && season != nil && episode != nil
            case .unknown: tmdb_id == nil && series_tmdb_id == nil && season == nil && episode == nil
            }
        }
    }

    struct Edition: Codable, Equatable {
        let work: Work
        let sha256: String
        let duration_ms: UInt64

        var valid: Bool {
            work.valid && (500...604_800_000).contains(duration_ms) && sha256.utf8.count == 64
                && sha256.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
        }
    }

    struct Scene: Codable, Equatable {
        let source: UInt16
        let start_ms: UInt64
        let end_ms: UInt64
    }

    struct Link: Codable, Equatable {
        let trigger: UInt16
        let requires: [UInt16]?
        let replay: [UInt16]
    }

    struct Instructions: Codable, Equatable {
        let scenes: [Scene]
        let order: [UInt16]?
        let links: [Link]?
    }

    let version: UInt16
    let editions: [Edition]
    let instructions: Instructions

    var durationMS: UInt64? {
        let scenes = instructions.scenes
        let order = instructions.order ?? []
        let links = instructions.links ?? []
        guard version == 1, (1...64).contains(editions.count), editions.allSatisfy(\.valid),
              (1...512).contains(scenes.count), order.count <= 512, links.count <= 128,
              !order.isEmpty || !links.isEmpty else { return nil }
        var used = Set<UInt16>()
        for scene in scenes {
            guard editions.indices.contains(Int(scene.source)),
                  scene.end_ms <= editions[Int(scene.source)].duration_ms,
                  scene.end_ms > scene.start_ms, scene.end_ms - scene.start_ms >= 500 else { return nil }
            used.insert(scene.source)
        }
        guard used.count == editions.count else { return nil }
        func length(_ indices: [UInt16]) -> UInt64? {
            var total: UInt64 = 0
            for index in indices {
                guard scenes.indices.contains(Int(index)) else { return nil }
                let scene = scenes[Int(index)]
                total += scene.end_ms - scene.start_ms
            }
            return total
        }
        for link in links {
            let required = link.requires ?? []
            guard scenes.indices.contains(Int(link.trigger)), required.count <= 64, !required.contains(link.trigger),
                  length(required) != nil, (1...12).contains(link.replay.count),
                  !link.replay.contains(link.trigger), let ms = length(link.replay), ms <= 90_000 else { return nil }
        }
        guard let duration = length(order), duration <= 43_200_000 else { return nil }
        return duration
    }

    func portableData() throws -> Data {
        guard durationMS != nil else { throw NativeRequestError.undecodable }
        let bytes = try JSONEncoder().encode(self)
        guard bytes.count <= Self.maxBytes else { throw NativeRequestError.tooLarge }
        return bytes
    }

    static func decode(_ data: Data) throws -> Self {
        guard data.count <= maxBytes else { throw NativeRequestError.tooLarge }
        let fields = try fieldCount(data)
        let parsed = try JSONDecoder().decode(Self.self, from: data)
        // Foundation ignores unknown keys and can collapse duplicate keys.
        // Re-encoding must preserve both the values and the number of fields.
        let encoded = try parsed.portableData()
        guard try fieldCount(encoded) == fields,
              let canonical = try JSONSerialization.jsonObject(with: encoded) as? NSDictionary,
              let original = try JSONSerialization.jsonObject(with: data) as? NSDictionary,
              original == canonical else { throw NativeRequestError.undecodable }
        return parsed
    }

    // Count only separators outside strings, including when a key is
    // escaped. Version 1 has at most six nested containers and its only
    // unquoted values are unsigned integers. Leave JSON parsing to Foundation.
    private static func fieldCount(_ data: Data) throws -> Int {
        var fields = 0
        var depth = 0
        var inString = false
        var escaped = false
        for byte in data {
            if inString {
                if escaped { escaped = false }
                else if byte == UInt8(ascii: "\\") { escaped = true }
                else if byte == UInt8(ascii: "\"") { inString = false }
                continue
            }
            switch byte {
            case UInt8(ascii: "\""): inString = true
            case UInt8(ascii: ":"): fields += 1
            case UInt8(ascii: "{"), UInt8(ascii: "["):
                depth += 1
                guard depth <= 8 else { throw NativeRequestError.undecodable }
            case UInt8(ascii: "}"), UInt8(ascii: "]"):
                depth -= 1
                guard depth >= 0 else { throw NativeRequestError.undecodable }
            case 9, 10, 13, 32, UInt8(ascii: ","), 48...57: break
            default: throw NativeRequestError.undecodable
            }
        }
        guard !inString, depth == 0 else { throw NativeRequestError.undecodable }
        return fields
    }

    static func read(_ url: URL) throws -> Self {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard url.isFileURL else { throw NativeRequestError.invalidPath }
        let info = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey])
        guard info.isRegularFile == true, info.isSymbolicLink != true,
              let size = info.fileSize, (1...maxBytes).contains(size) else { throw NativeRequestError.invalidPath }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        guard let data = try file.read(upToCount: maxBytes + 1), data.count == size else {
            throw NativeRequestError.undecodable
        }
        return try decode(data)
    }
}

struct StoryBinding: Codable, Equatable {
    let file_id: UUID
    let revision: String

    var valid: Bool {
        file_id.uuidString != "00000000-0000-0000-0000-000000000000" && (1...512).contains(revision.utf8.count)
    }
}

/// Local-only cut. Never passed to the export picker.
struct StoryLocalCut: Codable {
    let sources: [StoryBinding]
    let instructions: StoryManifest.Instructions
}

struct StoryImport: Encodable {
    let manifest: StoryManifest
    let sources: [StoryBinding]
    var name: String
}

enum StoryImportError: Error {
    case unavailable, otherCut, ambiguous
}

extension StoryConnection {
    private struct Inspection: Encodable {
        let manifest: StoryManifest
        let files: [UUID]
    }
    private struct Matching: Decodable {
        struct Match: Decodable {
            let status: String
            let binding: StoryBinding?
        }
        let sources: [Match]
    }

    func manifest(for edit: StorySavedEdit) async throws -> StoryManifest {
        guard canManage, edit.valid else { throw NativeRequestError.notReady }
        let manifest: StoryManifest = try await json(
            NativeRequest(path: "api/v1/story/edits/\(edit.id.uuidString.lowercased())", evidence: .accessRefusal),
            limit: StoryManifest.maxBytes + 1024)
        guard manifest.durationMS == edit.duration_ms else { throw NativeRequestError.undecodable }
        return manifest
    }

    func export(_ edit: StorySavedEdit) async throws -> Data {
        try await manifest(for: edit).portableData()
    }

    func inspect(_ manifest: StoryManifest, source: StorySource) async throws -> StoryImport {
        guard canManage, source.enabled, source.can_manage == true,
              manifest.durationMS != nil else { throw NativeRequestError.notReady }
        let request = Inspection(manifest: manifest, files: manifest.editions.count == 1 ? [source.file_id] : [])
        let answer: Matching = try await json(.json(.post, path: "api/v1/story/edits/inspect",
                                                    body: request, evidence: .accessRefusal), limit: 64 * 1024)
        guard answer.sources.count == manifest.editions.count else { throw NativeRequestError.undecodable }
        let matches = try answer.sources.map { match -> StoryBinding in
            switch match.status {
            case "exact":
                guard let binding = match.binding, binding.valid else {
                    throw NativeRequestError.undecodable
                }
                return binding
            case "ambiguous": throw StoryImportError.ambiguous
            case "other_cut": throw StoryImportError.otherCut
            default: throw StoryImportError.unavailable
            }
        }
        guard matches.contains(StoryBinding(file_id: source.file_id, revision: source.revision)),
              Set(matches.map(\.file_id)).count == matches.count else { throw StoryImportError.unavailable }
        return StoryImport(manifest: manifest, sources: matches, name: "Imported edit")
    }

    func draft(_ instructions: StoryManifest.Instructions, source: StorySource,
               additional: [StoryBinding] = [], name: String) async throws -> StoryImport {
        guard canManage, source.enabled, source.can_manage == true else { throw NativeRequestError.notReady }
        let sources = [StoryBinding(file_id: source.file_id, revision: source.revision)] + additional
        guard sources.count <= 64, sources.allSatisfy(\.valid), Set(sources.map(\.file_id)).count == sources.count else {
            throw NativeRequestError.invalidPath
        }
        let draft = StoryLocalCut(sources: sources, instructions: instructions)
        let manifest: StoryManifest = try await json(.json(.post, path: "api/v1/story/edits/draft",
            body: draft, evidence: .accessRefusal), limit: StoryManifest.maxBytes + 1024)
        guard manifest.durationMS != nil, manifest.editions.count == sources.count,
              manifest.instructions == instructions else { throw NativeRequestError.undecodable }
        return StoryImport(manifest: manifest, sources: sources, name: name)
    }

    func save(_ request: StoryImport) async throws -> StorySavedEdit {
        guard canManage, let duration = request.manifest.durationMS,
              request.sources.count == request.manifest.editions.count else { throw NativeRequestError.invalidPath }
        let result: StorySavedEdit = try await json(.json(.post, path: "api/v1/story/edits",
                                                         body: request, evidence: .accessRefusal))
        guard result.valid, result.duration_ms == duration, result.name == request.name else {
            throw NativeRequestError.undecodable
        }
        return result
    }
}
