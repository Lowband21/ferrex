import Foundation

/// One share at a time. The filename visible to another app is constant.
/// A unique parent keeps a late share callback from clearing a newer export.
@MainActor
public final class NativeDiagnosticExports {
    public nonisolated static let fileName = "ferrex-diagnostics.zip"
    private let directory: URL
    private let lifetime: Duration
    public var onExpiry: (@MainActor (URL) -> Void)?
    private var generation = UUID()
    private var work: Task<URL, any Error>?
    private var active: URL?
    private var timeout: Task<Void, Never>?

    public convenience init(temporaryDirectory: URL = FileManager.default.temporaryDirectory) {
        self.init(temporaryDirectory: temporaryDirectory, lifetime: .seconds(900))
    }

    init(temporaryDirectory: URL, lifetime: Duration) {
        self.lifetime = lifetime
        let directory = temporaryDirectory.appendingPathComponent("FerrexDiagnostics-v1", isDirectory: true)
        self.directory = directory
        // The system might have killed the app while a share was on screen.
        try? Self.prune(directory)
    }

    public func prepare(_ snapshot: NativeDiagnosticSnapshot) async throws -> URL {
        try Task.checkCancellation()
        invalidate()
        let expected = generation
        let base = directory
        let task = Task.detached(priority: .utility) {
            let data = try snapshot.archive()
            try Task.checkCancellation()
            let folder = base.appendingPathComponent(expected.uuidString, isDirectory: true)
            let file = folder.appendingPathComponent(NativeDiagnosticExports.fileName)
            let manager = FileManager.default
            try manager.createDirectory(at: base, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
            try Self.requireDirectory(base)
            try manager.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            do {
                #if os(iOS)
                try data.write(to: file, options: [.atomic, .completeFileProtection])
                #else
                try data.write(to: file, options: [.atomic])
                #endif
                try Task.checkCancellation()
                return file
            } catch {
                try? FileManager.default.removeItem(at: folder)
                throw error
            }
        }
        work = task
        defer { if generation == expected { work = nil } }
        let file = try await withTaskCancellationHandler {
            try await task.value
        } onCancel: { task.cancel() }
        guard !Task.isCancelled, expected == generation else {
            try? FileManager.default.removeItem(at: file.deletingLastPathComponent())
            throw CancellationError()
        }
        active = file
        timeout = Task { [weak self, lifetime] in
            do { try await Task.sleep(for: lifetime) } catch { return }
            guard let self, !Task.isCancelled, self.active == file else { return }
            self.invalidate()
            self.onExpiry?(file)
        }
        return file
    }

    public func discard(_ file: URL) {
        guard active == file else { return }
        invalidate()
    }

    public func invalidate() {
        generation = UUID()
        work?.cancel()
        work = nil
        timeout?.cancel()
        timeout = nil
        if let active {
            self.active = nil
            if (try? Self.requireDirectory(directory)) != nil {
                try? FileManager.default.removeItem(at: active.deletingLastPathComponent())
            }
        }
    }

    public func clear() throws {
        invalidate()
        try Self.prune(directory)
    }

    private nonisolated static func requireDirectory(_ url: URL) throws {
        let type = try FileManager.default.attributesOfItem(atPath: url.path)[.type] as? FileAttributeType
        guard type == .typeDirectory else { throw CocoaError(.fileWriteNoPermission) }
    }

    private static func prune(_ directory: URL) throws {
        let manager = FileManager.default
        guard manager.fileExists(atPath: directory.path) else { return }
        try requireDirectory(directory)
        let entries = try manager.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.isSymbolicLinkKey, .isDirectoryKey])
        for folder in entries {
            guard let id = UUID(uuidString: folder.lastPathComponent), id.uuidString == folder.lastPathComponent else { continue }
            let values = try folder.resourceValues(forKeys: [.isSymbolicLinkKey, .isDirectoryKey])
            guard values.isDirectory == true, values.isSymbolicLink != true else { continue }
            try manager.removeItem(at: folder)
        }
    }
}
