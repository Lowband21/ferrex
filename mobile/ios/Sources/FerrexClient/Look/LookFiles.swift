import Foundation
import FerrexPresentationCore

/// The looks this phone keeps, so that the app has the right one before it draws for the first
/// time. Every account on a server has a folder with its colors and one picture, and `last` names
/// the folder of the account in use last. What cannot be read counts as missing.
struct LookFiles: Sendable {
    static let largestPicture = 8 << 20
    private static let largestLook = 64 << 10
    private static let ending = ".picture"

    let directory: URL

    init(directory: URL = URL.applicationSupportDirectory.appending(path: "Ferrex/Look", directoryHint: .isDirectory)) {
        self.directory = directory
    }

    @MainActor static func folder(server: ServerKey, account: AccountKey) -> String {
        FileShellStateStore.folder(ShellStoreScope(server: server, account: account))
    }

    var last: String? {
        guard let name = read("last", atMost: 64).flatMap({ String(data: $0, encoding: .utf8) }),
              name.isHexadecimal(digits: 64) else { return nil }
        return name
    }

    func remember(last folder: String) {
        write(Data(folder.utf8), to: "last")
    }

    func look(in folder: String) -> Look? {
        read("\(folder)/look.json", atMost: Self.largestLook).flatMap { try? JSONDecoder().decode(Look.self, from: $0) }
    }

    func picture(_ name: String, in folder: String) -> Data? {
        read("\(folder)/\(name)\(Self.ending)", atMost: Self.largestPicture)
    }

    /// Puts a picture beside the one in use, until a look names it.
    func add(_ picture: Data, as name: String, in folder: String) {
        write(picture, to: "\(folder)/\(name)\(Self.ending)")
    }

    /// Keeps a look, and only the picture that belongs to it. The phone may have had no room for
    /// that picture. Then the one before it stays in use.
    func keep(_ look: Look, in folder: String) {
        var kept = look
        if let name = look.picture, !hasFile("\(folder)/\(name)\(Self.ending)") { kept.picture = self.look(in: folder)?.picture }
        guard let bytes = try? JSONEncoder().encode(kept), write(bytes, to: "\(folder)/look.json"), kept == look else { return }
        let place = directory.appending(path: folder, directoryHint: .isDirectory)
        for name in (try? FileManager.default.contentsOfDirectory(atPath: place.path(percentEncoded: false))) ?? []
        where name.hasSuffix(Self.ending) && name != "\(look.picture ?? "")\(Self.ending)" {
            try? FileManager.default.removeItem(at: place.appending(path: name, directoryHint: .notDirectory))
        }
    }

    private func hasFile(_ path: String) -> Bool {
        let file = directory.appending(path: path, directoryHint: .notDirectory)
        return (try? file.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true
    }

    private func read(_ path: String, atMost largest: Int) -> Data? {
        let file = directory.appending(path: path, directoryHint: .notDirectory)
        guard let size = try? file.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= largest,
              let bytes = try? Data(contentsOf: file), !bytes.isEmpty, bytes.count <= largest else { return nil }
        return bytes
    }

    @discardableResult
    private func write(_ bytes: Data, to path: String) -> Bool {
        let file = directory.appending(path: path, directoryHint: .notDirectory)
        do {
            try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try bytes.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        } catch {
            return false
        }
        // Like the rest of what the server tells, this does not belong in a backup.
        var root = directory
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? root.setResourceValues(values)
        return true
    }
}
