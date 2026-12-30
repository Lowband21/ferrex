import SwiftUI
import UIKit
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient
@testable import FerrexDesign

/// The app on a phone, with the development library or with the recorded answers of a server.
@MainActor
final class LookPhone {
    @Observable
    final class Front { var phase = ScenePhase.active }

    private struct Root: View {
        let app: ClientAppModel
        let front: Front

        var body: some View { FerrexClientRoot(app: app).environment(\.scenePhase, front.phase) }
    }

    enum Page: Hashable {
        case connect, signIn, title, channel, sheet
        case top(NavDestination)
        case settings([SettingsRoute])

        /// Those that `LookPhone()` can open, and those of `LookPhone.recorded()`.
        @MainActor static let development: [Page] = [
            .connect, .signIn, .top(.home), .top(.libraries), .top(.search), .settings([]), .settings([.appAndConnection]),
            .settings([.appAndConnection, .diagnostics]), .settings([.appAndConnection, .about]), .title, .sheet,
        ]
        @MainActor static let recorded: [Page] = [
            .top(.home), .top(.libraries), .top(.collections), .top(.channels), .channel, .settings([]), .settings([.server]),
            .settings([.profile]), .settings([.devices]), .settings([.sessions]), .settings([.administration(.users)]),
            .settings([.administration(.roles)]), .settings([.administration(.security)]), .settings([.administration(.libraries)]),
        ]

        var hasPicture: Bool { ![.title, .sheet].contains(self) }

        /// How far from the left the marks of the channels stand. Each kind has its own color in every look.
        var marks: Int { self == .channel || self == .top(.channels) ? 120 : 0 }
    }

    let app: ClientAppModel
    let front = Front()
    private(set) lazy var screen = LookScreen(Root(app: app, front: front), height: height)
    private let height: CGFloat
    private let looks: LookFiles?
    /// Has to be there as long as the phone asks it.
    private let server: CorpusDataFixture?
    private let suite = "ferrex.look.tests.\(UUID().uuidString)"

    /// `runtime` replaces the development library.
    init(looks: LookFiles? = nil, runtime: FakeSessionRuntime? = nil, server: CorpusDataFixture? = nil, height: CGFloat = 844) {
        self.looks = looks
        self.server = server
        self.height = height
        let preferences = UserDefaultsPreferenceStore(suiteName: suite)
        var composition = ClientComposition.development(shellStore: ShellMemoryStore(), clock: FixedClock(), preferences: preferences)
        if let runtime {
            composition = ClientComposition(kind: .live, makeRuntime: { runtime }, clock: FixedClock(), shellStore: ShellMemoryStore(),
                                            restoreReader: nil, preferences: preferences,
                                            makeData: { _ in server?.data.makeClientData() ?? ClientData() })
        }
        composition.looks = looks
        app = ClientAppModel(composition: composition)
    }

    static func recorded() throws -> LookPhone {
        LookPhone(runtime: FakeSessionRuntime(state: .ready(CorpusSession.identity())), server: try answers())
    }

    func show() {
        app.start()
        _ = screen
    }

    func signIn() async throws {
        await app.session.connect()
        app.session.usernameDraft = "alice"
        await app.session.signIn(password: "secret")
        XCTAssertEqual(app.session.route, .content)
    }

    func open(_ page: Page) async throws {
        if page != .connect, page != .signIn, app.session.route != .content { try await signIn() }
        switch page {
        case .connect: break
        case .signIn: await app.session.connect()
        case .top(let destination): app.shell.select(destination)
        case .channel:
            app.browse?.features?.channelGuide.selectedID = Self.channel
            app.shell.select(.home)
            await screen.settle(0.1)
            app.shell.select(.channels)
        case .settings(let path):
            app.shell.select(.account)
            // One page does not become another: people go back to the list first.
            app.account.path = []
            await screen.settle()
            app.account.path = path
        case .title:
            app.shell.select(.libraries)
            let browse = try XCTUnwrap(app.browse)
            await browse.library.loadIfNeeded()
            let card = try XCTUnwrap(browse.library.currentPage?.cards.first)
            let route = try XCTUnwrap(browse.library.route(forCard: card.key))
            let navigator = PhoneShellBrowseNavigator(shell: app.shell)
            navigator.openDetail(route, title: card.title, caller: navigator.caller, leaving: nil)
        case .sheet: app.integrations.panel = .diagnostics(UUID())
        }
        await screen.settle()
    }

    func close() {
        screen.close()
        UserDefaults.standard.removePersistentDomain(forName: suite)
        if let looks { try? FileManager.default.removeItem(at: looks.directory) }
    }

    private static let channel = LibraryFixtures.id(0xca1)

    private static func answers() throws -> CorpusDataFixture {
        let fixture = CorpusDataFixture()
        fixture.data.makeRequestID = { LibraryFixtures.id(0xbeef) }
        let me = "api/v1/users/me"
        let admin = #"{"id":"\#(LibraryFixtures.id(0xe1))","name":"admin","description":null,"is_system":true,"created_at":1700000000}"#
        let texts: [String: String] = [
            me: #"{"id":"\#(CorpusSession.account)","username":"anna","display_name":"Anna","is_active":true}"#,
            "\(me)/permissions": #"{"user_id":"\#(CorpusSession.account)","permissions":{},"roles":[\#(admin)]}"#,
            "api/v1/auth/device/trusted": "[]",
            ServerFakeSource.health: ServerSample.health,
            ServerFakeSource.playback: ServerSample.playback(ServerSample.anna, ServerSample.ben),
            ServerFakeSource.libraries: ServerSample.libraries(ServerSample.scan("running")),
            ServerFakeSource.jobs: ServerSample.jobs,
        ]
        for (path, text) in texts { fixture.json.answer(path, LookSample.answer(text)) }
        let tablet = #"{"id":"\#(LibraryFixtures.id(0xafe))","user_id":"\#(CorpusSession.account)","device_name":"Tablet","last_active":1700000000}"#
        fixture.json.answer("api/v1/users/sessions", NativeResponse(status: 200, body: Data("[\(tablet)]".utf8)))
        let films = ClientCoreCorpus.catalogIndexLibraryMovies.text
            .replacingOccurrences(of: LibraryFixtures.id(0xbef1), with: LibraryFixtures.id(0xbeef))
        fixture.json.answer("api/v1/libraries/indices/all", NativeResponse(status: 200, body: Data(films.utf8)))
        let recorded: [String: ClientCoreCorpus.Answer] = [
            "\(me)/preferences": ClientCoreCorpus.accountPreferences,
            "api/v1/auth/device/list": ClientCoreCorpus.accountDevices,
            LiveLibraryIndex.capabilitiesPath: ClientCoreCorpus.catalogIndexCapabilitiesCurrent,
            "api/v1/users": ClientCoreCorpus.adminUsers,
            "api/v1/roles": ClientCoreCorpus.adminRoles,
            "api/v1/libraries": ClientCoreCorpus.adminLibraries,
            "api/v1/admin/security/password-policy": ClientCoreCorpus.adminSecurity,
            LiveHomeFeed.capabilitiesPath: ClientCoreCorpus.homeCapabilitiesSourceAware,
            "api/v1/home": ClientCoreCorpus.homeSourcesEveryRow,
            "api/v1/collections": ClientCoreCorpus.collectionDirectory,
            "api/v1/channels/capabilities": ClientCoreCorpus.channelCapabilities,
            "api/v1/channels": ClientCoreCorpus.channelDirectory,
            "api/v1/channel-mode": ClientCoreCorpus.channelMode,
            "api/v1/media/references:resolve": ClientCoreCorpus.movieReference,
        ]
        for (path, answer) in recorded { fixture.json.answer(path, corpus: answer) }
        // The definition and the session of a channel are read again by themselves.
        func part(_ answer: ClientCoreCorpus.Answer, _ take: (Any?) -> [[String: Any]]?) throws -> NativeResponse {
            let whole = try XCTUnwrap(JSONSerialization.jsonObject(with: answer.body) as? [String: Any])
            let first: [String: Any] = try XCTUnwrap(take(whole["data"])?.first)
            return NativeResponse(status: 200, body: try JSONSerialization.data(withJSONObject: ["status": "success", "data": first]))
        }
        fixture.json.answer("api/v1/channels/" + channel, try part(ClientCoreCorpus.channelDirectory) { $0 as? [[String: Any]] })
        fixture.json.answer("api/v1/channels/\(channel)/session", try part(ClientCoreCorpus.channelMode) {
            ($0 as? [String: Any])?["sessions"] as? [[String: Any]]
        })
        return fixture
    }
}

/// A sheet over an empty page, with what the root of the app gives to everything in it.
struct LookSheet<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        Color.black
            .ignoresSafeArea()
            .sheet(isPresented: .constant(true), content: content)
            .tint(.ferrex(.accent))
            .foregroundStyle(.ferrex(.text))
            .preferredColorScheme(.dark)
    }
}

/// A window with one view, and what stands in it.
@MainActor
final class LookScreen {
    let window: UIWindow
    let host: UIViewController

    init(_ view: some View, width: CGFloat = 390, height: CGFloat = 844) {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: width, height: height)
        host = UIHostingController(rootView: view)
        window.rootViewController = host
        window.isHidden = false
        host.view.layoutIfNeeded()
    }

    /// The next test begins with the shipped look.
    func close() {
        host.presentedViewController?.dismiss(animated: false)
        window.isHidden = true
        change(to: .shipped, nil)
    }

    func change(to palette: FerrexPalette, _ picture: FerrexDecodedImage?) {
        FerrexLook.current.show(palette)
        FerrexLook.current.show(picture: picture)
    }

    /// Time for what the view has started.
    func settle(_ seconds: Double = 0.7) async {
        let end = ContinuousClock.now.advanced(by: .seconds(seconds))
        while ContinuousClock.now < end {
            host.view.layoutIfNeeded()
            try? await Task.sleep(for: .milliseconds(20))
        }
    }

    /// The pixels once nothing moves any more.
    func still() async -> LookPixels {
        var last = pixels()
        for _ in 0..<20 {
            try? await Task.sleep(for: .milliseconds(150))
            let next = pixels()
            if next == last { break }
            last = next
        }
        return last
    }

    func pixels() -> LookPixels { LookPixels(image()) }

    func image() -> UIImage {
        draw { _ in self.window.drawHierarchy(in: self.window.bounds, afterScreenUpdates: true) }
    }

    /// What the picture looks like that fills this screen.
    func ground() -> LookPixels {
        let picture = FerrexLook.current.picture.map { UIImage(cgImage: $0.cgImage) } ?? UIImage()
        let screen = window.bounds.size
        let part = max(screen.width / max(picture.size.width, 1), screen.height / max(picture.size.height, 1))
        let size = CGSize(width: picture.size.width * part, height: picture.size.height * part)
        let place = CGPoint(x: (screen.width - size.width) / 2, y: (screen.height - size.height) / 2)
        return LookPixels(draw { _ in picture.draw(in: CGRect(origin: place, size: size)) })
    }

    private func draw(_ actions: (UIGraphicsImageRendererContext) -> Void) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        format.preferredRange = .standard
        return UIGraphicsImageRenderer(bounds: window.bounds, format: format).image(actions: actions)
    }

    /// Changes to the red look and asks for its canvas, for rows in its own tone and for nothing of the look before.
    /// `hasWhite` is for what the system keeps white.
    func checkGrounds(_ name: String, hasWhite: Bool = false) async {
        let before = await still()
        change(to: LookSample.red, nil)
        let red = await still()
        XCTAssertGreaterThan(red.share(of: LookSample.red[.canvas]), 0.1, "\(name) stands on another ground")
        XCTAssertGreaterThan(red.share(of: LookSample.red[.drawer]), 0.04, "\(name) has other rows")
        if !hasWhite { XCTAssertNil(red.leftovers(of: before), "\(name) keeps a color") }
    }

    func find<Kind: UIView>(_ kind: Kind.Type) -> Kind? { all(kind).first }

    func scrolls() -> [UIScrollView] { all(UIScrollView.self) }

    private func all<Kind: UIView>(_ kind: Kind.Type) -> [Kind] {
        func below(_ view: UIView) -> [Kind] { ((view as? Kind).map { [$0] } ?? []) + view.subviews.flatMap { below($0) } }
        return below(host.view)
    }
}

struct LookPixels: Equatable {
    private(set) var width = 0
    private(set) var height = 0
    private var bytes: [UInt8] = []

    init(_ image: UIImage) {
        guard let picture = image.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB) else { return }
        width = picture.width
        height = picture.height
        bytes = [UInt8](repeating: 0, count: width * height * 4)
        let place = CGRect(x: 0, y: 0, width: width, height: height)
        bytes.withUnsafeMutableBytes { buffer in
            let context = CGContext(data: buffer.baseAddress, width: picture.width, height: picture.height, bitsPerComponent: 8,
                                    bytesPerRow: picture.width * 4, space: space,
                                    bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
            context?.draw(picture, in: place)
        }
    }

    func color(x: Int, y: Int) -> [Int] { (0..<3).map { Int(bytes[(y * width + x) * 4 + $0]) } }

    /// The part of all pixels in this color.
    func share(of color: FerrexARGB) -> Double {
        share { bytes[$0] == color.red && bytes[$0 + 1] == color.green && bytes[$0 + 2] == color.blue }
    }

    /// The part of all pixels that are the same at the same place, as far as those of a scaled picture can be.
    func share(like other: LookPixels) -> Double {
        share { change(from: other, at: $0) <= 5 }
    }

    /// Where a red look still has a color of the look before, nil if nowhere. That is what is white, what leans to
    /// green or blue more than the grays of the system do, and every other color but a red that has not changed.
    func leftovers(of before: LookPixels, right column: Int = 0, metadataCredit: Bool = false) -> String? {
        let remaining = places { at in
            guard at / 4 % width >= column else { return false }
            let (red, green, blue) = (Int(bytes[at]), Int(bytes[at + 1]), Int(bytes[at + 2]))
            if min(green, blue) > 200 || max(green, blue) > red + 12 { return true }
            let colored = max(green, blue) > red / 3 && max(red, green, blue) - min(red, green, blue) > 24
            return colored && change(from: before, at: at) <= 2
        }
        if metadataCredit {
            // About keeps the official TMDB wordmark on a black tile.
            // Require a single unchanged mark at its displayed size. Other
            // settings rows, headings and the notice must still change.
            let columns = remaining.map { $0 / 4 % width }
            guard let left = columns.min(), let right = columns.max(),
                  let first = remaining.first, let last = remaining.last else {
                return "Missing the original metadata credit"
            }
            if (120...124).contains(right - left + 1),
               (15...19).contains(last / 4 / width - first / 4 / width + 1),
               remaining.allSatisfy({ change(from: before, at: $0) <= 2 }) {
                return nil
            }
        }
        return said(remaining)
    }

    /// Where this looks different, nil if nowhere. Glass is never quite the same twice.
    func difference(from other: LookPixels) -> String? {
        said(places { change(from: other, at: $0) > 12 })
    }

    private func change(from other: LookPixels, at: Int) -> Int {
        max(abs(Int(bytes[at]) - Int(other.bytes[at])), abs(Int(bytes[at + 1]) - Int(other.bytes[at + 1])),
            abs(Int(bytes[at + 2]) - Int(other.bytes[at + 2])))
    }

    private func places(_ fits: (Int) -> Bool) -> [Int] {
        stride(from: 0, to: bytes.count, by: 4).filter(fits)
    }

    private func share(_ fits: (Int) -> Bool) -> Double {
        Double(places(fits).count) / Double(max(width * height, 1))
    }

    private func said(_ places: [Int]) -> String? {
        guard let first = places.first, let last = places.last else { return nil }
        let columns = places.map { $0 / 4 % width }
        let example = color(x: first / 4 % width, y: first / 4 / width)
        return "\(places.count) at x \(columns.min() ?? 0)-\(columns.max() ?? 0) y \(first / 4 / width)-\(last / 4 / width) \(example)"
    }
}
