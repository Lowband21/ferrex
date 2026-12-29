import Foundation
import Observation
import FerrexDesign
import FerrexFoundation
import FerrexPresentationCore

/// Gives the app the colors and the picture that its account has. Somebody chooses them in the
/// desktop app, and the server keeps them with the account.
///
/// Nobody hears about a failure: the app stays as it is, and the server is asked again later.
@MainActor
@Observable
final class LookWatch {
    /// An account while it is signed in and verified.
    struct Visit: Hashable {
        let folder: String
        let number: Int
    }

    private(set) var visit: Visit?
    /// Whose look the app has. Signing out changes nothing about it.
    @ObservationIgnored private var folder: String?
    /// The look the app has. Its picture is the one on the screen, not one on its way.
    @ObservationIgnored private var look = Look()
    @ObservationIgnored private var visits = 0
    private let files: LookFiles
    private let send: ClientRequestSend
    private let shown: FerrexLook
    private let pause: @Sendable (Double) async throws -> Void

    /// Shows the look of the account in use last at once, before anything is drawn.
    init(files: LookFiles, send: @escaping ClientRequestSend, shown: FerrexLook = .current,
         pause: @escaping @Sendable (Double) async throws -> Void = { try await Task.sleep(for: .seconds($0)) }) {
        self.files = files
        self.send = send
        self.shown = shown
        self.pause = pause
        if let last = files.last { open(last) }
    }

    func follow(_ state: NativeSessionState) {
        guard let identity = state.identity else {
            visit = nil
            return
        }
        let folder = LookFiles.folder(server: identity.server, account: identity.account)
        // Access is verified again and again, and that is no new visit.
        guard visit?.folder != folder else { return }
        visits += 1
        visit = Visit(folder: folder, number: visits)
        guard self.folder != folder else { return }
        files.remember(last: folder)
        open(folder)
    }

    /// Asks for the look of this visit while the app is in front, which is as long as the task runs.
    func watch() async {
        guard let visit else { return }
        var failures = 0
        while true {
            switch await ask(for: visit) {
            case .known: failures = 0
            case .failed: failures += 1
            case .over: return
            }
            let seconds = min(15 * pow(2, Double(failures)), 300)
            do { try await pause(seconds) } catch { return }
            guard isCurrent(visit) else { return }
        }
    }

    private enum Answer {
        case known, failed, over
    }

    private func ask(for visit: Visit) async -> Answer {
        // A picture that is gone means that the look is another one by now.
        for _ in 0..<2 {
            guard let answer = try? await send(Self.lookRequest) else { return .failed }
            guard isCurrent(visit) else { return .over }
            // An older server has no looks. It may be a newer one when the app is opened again.
            if answer.status == 404 { return .over }
            guard answer.isSuccess, let next = try? answer.decodeEnvelope(Look.self) else { return .failed }
            // The colors count at once. The old picture stays until the new one is there.
            take(Look(colors: next.colors, picture: next.picture == nil ? nil : look.picture))
            guard let name = next.picture, name != look.picture else { return .known }
            guard let file = try? await send(Self.pictureRequest(name)) else { return .failed }
            if file.status == 404 { continue }
            guard file.isSuccess,
                  let picture = await Self.unpack(file.body, as: name, in: visit.folder, of: files) else { return .failed }
            guard isCurrent(visit) else { return .over }
            shown.show(picture: picture)
            take(Look(colors: next.colors, picture: name))
            return .known
        }
        return .failed
    }

    private func isCurrent(_ visit: Visit) -> Bool {
        self.visit == visit && !Task.isCancelled
    }

    /// Shows what is kept of an account, or the shipped look.
    private func open(_ folder: String) {
        self.folder = folder
        look = files.look(in: folder) ?? Look()
        let picture = look.picture.flatMap { files.picture($0, in: folder) }.flatMap(Self.decoded)
        // Without its file it has to come from the server again.
        if picture == nil { look.picture = nil }
        shown.show(FerrexPalette(look.colors))
        shown.show(picture: picture)
    }

    private func take(_ next: Look) {
        guard let folder, next != look else { return }
        look = next
        files.keep(next, in: folder)
        shown.show(FerrexPalette(next.colors))
        if next.picture == nil { shown.show(picture: nil) }
    }

    private static let lookRequest = NativeRequest(path: "api/v1/users/me/look", evidence: [], maximumResponseBytes: 64 << 10)

    private static func pictureRequest(_ name: String) -> NativeRequest {
        NativeRequest(path: "api/v1/users/me/look/pictures/\(name)", accept: .mediaType("image/png"), evidence: [],
                      maximumResponseBytes: LookFiles.largestPicture)
    }

    /// Not on the main actor: somebody who scrolls meanwhile would feel it.
    private nonisolated static func unpack(_ bytes: Data, as name: String, in folder: String,
                                           of files: LookFiles) async -> FerrexDecodedImage? {
        guard let picture = decoded(bytes) else { return nil }
        files.add(bytes, as: name, in: folder)
        return picture
    }

    private nonisolated static func decoded(_ bytes: Data) -> FerrexDecodedImage? {
        let size = ArtworkTarget(width: 1536, height: 1024)
        return try? ArtworkDecoder.decode(bytes, covering: size, maximumPixels: 1 << 24).image
    }
}
