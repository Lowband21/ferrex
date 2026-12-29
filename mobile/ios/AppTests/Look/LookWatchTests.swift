import Foundation
import UIKit
import XCTest
import FerrexFoundation
import FerrexPresentationCore
@testable import FerrexClient
@testable import FerrexDesign

final class LookWatchTests: XCTestCase {
    private static let question = "api/v1/users/me/look"
    private static let firstPicture = "api/v1/users/me/look/pictures/" + LookSample.first
    private static let secondPicture = "api/v1/users/me/look/pictures/" + LookSample.second
    private static let violet = FerrexARGB(0xFFB9_A7E8)
    private static let coral = FerrexARGB(0xFFF0_8A7A)

    /// A phone with its files and its server. `restart` is what a new process finds.
    @MainActor
    private final class Phone {
        let files = LookSample.files()
        let server = FakeJSONServer()
        let time = ServerFakeTime()
        private(set) var shown = FerrexLook()
        private(set) lazy var watch = make()
        private var rests = 0

        func restart() {
            shown = FerrexLook()
            watch = make()
        }

        private func make() -> LookWatch {
            LookWatch(files: files, send: { [server] in try await server.send($0) }, shown: shown,
                      pause: { [weak self] in try await self?.rest($0) })
        }

        private func rest(_ seconds: Double) async throws {
            rests += 1
            try await time.wait(seconds)
        }

        var accent: FerrexARGB { shown.palette[.accent] }

        func answers(_ accent: String, _ picture: String = LookSample.first) {
            server.answer(LookWatchTests.question, LookSample.answer(accent: accent, picture: picture))
        }

        /// Asks once, with everything that belongs to it.
        func ask() async {
            let before = rests
            let task = Task { await watch.watch() }
            let end = ContinuousClock.now.advanced(by: .seconds(10))
            while rests == before, ContinuousClock.now < end { try? await Task.sleep(for: .milliseconds(2)) }
            XCTAssertGreaterThan(rests, before, "Nobody waits for the next question")
            task.cancel()
            await task.value
        }

        func clear() { try? FileManager.default.removeItem(at: files.directory) }
    }

    private func ready(_ account: String = "anna", server: String = "https://one.example", epoch: UInt64 = 1) -> NativeSessionState {
        .ready(SessionFixtures.identity(account: account, server: server, epoch: epoch))
    }

    /// Long enough for a request that should not be there.
    @MainActor
    private func settle() async { try? await Task.sleep(for: .milliseconds(60)) }

    @MainActor
    private func until(_ what: String, line: UInt = #line, _ condition: () -> Bool) async {
        let end = ContinuousClock.now.advanced(by: .seconds(10))
        while !condition() {
            guard ContinuousClock.now < end else { return XCTFail("It never came to this: \(what)", line: line) }
            try? await Task.sleep(for: .milliseconds(2))
        }
    }

    @MainActor
    func testItAsksAtOnceAndThenEveryFifteenSeconds() async {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        await phone.watch.watch()
        XCTAssertEqual(phone.server.paths(), [], "Nobody is signed in")

        phone.watch.follow(ready())
        let front = Task { await phone.watch.watch() }
        await until("the first look") { phone.shown.picture != nil }
        XCTAssertEqual(phone.accent, Self.violet)
        XCTAssertEqual(phone.shown.picture?.cgImage.width, 1536)
        XCTAssertEqual(phone.server.paths(), [Self.question, Self.firstPicture])
        XCTAssertTrue(phone.server.requests.allSatisfy { $0.method == .get && $0.evidence == [] },
                      "A failure must not touch the connection")
        await settle()
        phone.time.pass(14)
        await settle()
        XCTAssertEqual(phone.server.count(Self.question), 1)
        phone.answers("#F08A7AFF")
        phone.time.pass(1)
        await until("the next look") { phone.accent == Self.coral }
        XCTAssertEqual(phone.server.count(Self.firstPicture), 1, "The same name is the same picture")
        // Access is verified again while the app is open.
        let visit = phone.watch.visit
        phone.watch.follow(ready(epoch: 2))
        XCTAssertEqual(phone.watch.visit, visit)
        front.cancel()
        await front.value
        phone.time.pass(60)
        await settle()
        XCTAssertEqual(phone.server.count(Self.question), 2, "Nobody asks behind another app")
    }

    @MainActor
    func testItAsksLessAndLessOftenWhileNobodyAnswers() async {
        let files = LookSample.files()
        defer { try? FileManager.default.removeItem(at: files.directory) }
        let log = Waits(end: 12)
        let shown = FerrexLook()
        let watch = LookWatch(files: files, send: { _ in try log.answer() }, shown: shown, pause: { try await log.wait($0) })
        watch.follow(ready())
        await watch.watch()
        XCTAssertEqual(log.seconds, [30, 60, 120, 240, 300, 300, 15, 15, 30, 60, 15, 15])
        XCTAssertEqual(shown.palette, .shipped)
    }

    /// Answers in turn: silence, refusals and nonsense, then something, trouble once more, and then a look.
    @MainActor
    private final class Waits {
        private(set) var seconds: [Double] = []
        private let end: Int
        private var asked = 0

        init(end: Int) { self.end = end }

        func wait(_ seconds: Double) throws {
            self.seconds.append(seconds)
            if self.seconds.count == end { throw CancellationError() }
        }

        func answer() throws -> NativeResponse {
            asked += 1
            switch asked {
            case 1: throw NativeRequestError.unreachable
            case 2: return NativeResponse(status: 500)
            case 3: return NativeResponse(status: 403)
            case 4: return NativeResponse(status: 200, body: Data("<html>".utf8))
            case 5: return LookSample.answer("[]")
            case 6: throw NativeRequestError.tooLarge
            case 9: throw NativeRequestError.stale
            case 10: return NativeResponse(status: 503)
            default: return LookSample.answer(#"{"colors":{}}"#)
            }
        }
    }

    @MainActor
    func testAnOlderServerIsAskedAgainOnlyWhenTheAppComesBack() async {
        let phone = Phone()
        defer { phone.clear() }
        phone.watch.follow(ready())
        await phone.watch.watch()
        XCTAssertEqual(phone.server.paths(), [Self.question])
        XCTAssertEqual(phone.shown.palette, .shipped)
        XCTAssertNil(phone.shown.picture)

        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        await phone.ask()
        XCTAssertEqual(phone.accent, Self.violet)
        phone.server.answer(Self.question, NativeResponse(status: 404))
        await phone.watch.watch()
        XCTAssertEqual(phone.accent, Self.violet, "What this account had before stays")
        XCTAssertNotNil(phone.shown.picture)
        phone.restart()
        XCTAssertEqual(phone.accent, Self.violet)
    }

    @MainActor
    func testTheLookIsThereBeforeAnybodyAsksAndStaysAfterSignOut() async {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        phone.watch.follow(ready())
        await phone.ask()
        XCTAssertNotNil(phone.shown.picture)
        phone.watch.follow(.signedOut(server: "https://one.example", reason: .noSession))
        XCTAssertNil(phone.watch.visit)
        XCTAssertEqual(phone.accent, Self.violet)

        let asked = phone.server.requests.count
        phone.restart()
        XCTAssertEqual(phone.accent, Self.violet, "The first frame has it")
        XCTAssertEqual(phone.shown.picture?.cgImage.width, 1536)
        XCTAssertEqual(phone.server.requests.count, asked)
        phone.watch.follow(.connecting(server: nil))
        XCTAssertEqual(phone.accent, Self.violet)
        phone.watch.follow(ready())
        XCTAssertNotNil(phone.shown.picture)
        await phone.ask()
        XCTAssertEqual(phone.server.count(Self.firstPicture), 1, "The kept picture is the one that is named")
    }

    @MainActor
    func testAnotherAccountHasItsOwnLookAtOnce() async {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        phone.watch.follow(ready())
        await phone.ask()
        let visit = phone.watch.visit
        phone.watch.follow(.authenticating(server: "https://one.example"))
        XCTAssertEqual(phone.accent, Self.violet)

        phone.watch.follow(ready("ben"))
        XCTAssertNotEqual(phone.watch.visit, visit)
        XCTAssertEqual(phone.shown.palette, .shipped, "Nothing is known of Ben yet")
        XCTAssertNil(phone.shown.picture)
        phone.restart()
        XCTAssertEqual(phone.shown.palette, .shipped, "Ben was here last")
        phone.watch.follow(ready())
        XCTAssertEqual(phone.accent, Self.violet)
        XCTAssertNotNil(phone.shown.picture)
        phone.watch.follow(ready(server: "https://two.example"))
        XCTAssertEqual(phone.shown.palette, .shipped, "The same name on another server is somebody else")
    }

    @MainActor
    func testAnAnswerForSomebodyElseIsDropped() async {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        for path in [Self.question, Self.firstPicture] {
            phone.server.held = [path]
            phone.watch.follow(ready())
            let anna = Task { await phone.watch.watch() }
            await phone.server.waitForHeldRequest()
            let before = phone.accent
            phone.watch.follow(ready("ben"))
            phone.server.release()
            await anna.value
            XCTAssertEqual(before, path == Self.question ? FerrexPalette.shipped[.accent] : Self.violet)
            XCTAssertEqual(phone.shown.palette, .shipped, path)
            XCTAssertNil(phone.shown.picture, path)
        }
        phone.restart()
        XCTAssertEqual(phone.shown.palette, .shipped, "Nothing was kept under the wrong name")
    }

    @MainActor
    func testTheOldPictureStaysUntilTheNewOneIsThere() async throws {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        phone.watch.follow(ready())
        await phone.ask()
        let old = try XCTUnwrap(phone.shown.picture)

        phone.answers("#F08A7AFF", LookSample.second)
        phone.server.answer(Self.secondPicture, NativeResponse(status: 200, body: Data([1, 2, 3])))
        await phone.ask()
        XCTAssertEqual(phone.accent, Self.coral, "The colors count at once")
        XCTAssertEqual(phone.shown.picture, old, "That was no picture")
        phone.restart()
        XCTAssertEqual(phone.accent, Self.coral)
        XCTAssertNotNil(phone.shown.picture)

        phone.watch.follow(ready())
        phone.server.answer(Self.secondPicture, NativeResponse(status: 200, body: LookSample.picture(.orange)))
        await phone.ask()
        XCTAssertNotEqual(phone.shown.picture, old)
        XCTAssertEqual(phone.server.count(Self.secondPicture), 2)
        let folder = LookFiles.folder(server: "https://one.example", account: "anna")
        XCTAssertNil(phone.files.picture(LookSample.first, in: folder), "Only the newest one is kept")
        XCTAssertNotNil(phone.files.picture(LookSample.second, in: folder))
    }

    /// A phone that is nearly full has room for the colors and none for the picture.
    @MainActor
    func testAPictureThatCannotBeKeptLeavesTheOldOneForTheNextStart() async throws {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        phone.watch.follow(ready())
        await phone.ask()
        let old = try XCTUnwrap(phone.shown.picture)

        // No file can take the place of a folder. With other colors the app would clear it away first.
        let folder = LookFiles.folder(server: "https://one.example", account: "anna")
        let place = phone.files.directory.appending(path: "\(folder)/\(LookSample.second).picture")
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: false)
        phone.answers("#B9A7E8FF", LookSample.second)
        phone.server.answer(Self.secondPicture, NativeResponse(status: 200, body: LookSample.picture(.orange)))
        await phone.ask()
        XCTAssertNotEqual(phone.shown.picture, old, "It is shown all the same")
        phone.restart()
        XCTAssertEqual(phone.accent, Self.violet)
        XCTAssertNotNil(phone.shown.picture)
        XCTAssertEqual(phone.files.look(in: folder)?.picture, LookSample.first)

        try FileManager.default.removeItem(at: place)
        phone.watch.follow(ready())
        await phone.ask()
        XCTAssertEqual(phone.server.count(Self.secondPicture), 2, "It is fetched again")
        XCTAssertEqual(phone.files.look(in: folder)?.picture, LookSample.second)
        XCTAssertNotNil(phone.files.picture(LookSample.second, in: folder))
        XCTAssertNil(phone.files.picture(LookSample.first, in: folder))
    }

    /// Without its grain the soft tones of a picture show bands.
    @MainActor
    func testEveryPixelOfThePictureArrives() async throws {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookGrain.file()))
        phone.watch.follow(ready())
        await phone.ask()
        XCTAssertEqual(phone.server.requests.map(\.accept), [.json, .mediaType("image/png")])
        XCTAssertEqual(phone.server.requests.map(\.maximumResponseBytes), [64 << 10, 8 << 20])
        for _ in 0..<2 {
            let picture = LookPixels(UIImage(cgImage: try XCTUnwrap(phone.shown.picture).cgImage))
            XCTAssertEqual([picture.width, picture.height], [LookGrain.width, LookGrain.height])
            let wrong = stride(from: 0, to: picture.width * picture.height, by: 37).filter {
                let (x, y) = ($0 % picture.width, $0 / picture.width)
                return picture.color(x: x, y: y) != LookGrain.color(x: x, y: y)
            }
            XCTAssertEqual(wrong.count, 0)
            // The next one comes from the phone's own file.
            phone.restart()
        }
    }

    @MainActor
    func testAPictureThatIsGoneMeansANewerLook() async {
        let phone = Phone()
        defer { phone.clear() }
        phone.server.answer(Self.question, LookSample.answer(accent: "#B9A7E8FF", picture: LookSample.first),
                            LookSample.answer(accent: "#F08A7AFF", picture: LookSample.second))
        phone.server.answer(Self.secondPicture, NativeResponse(status: 200, body: LookSample.picture()))
        phone.watch.follow(ready())
        let task = Task { await phone.watch.watch() }
        await until("the second picture") { phone.shown.picture != nil }
        XCTAssertEqual(phone.accent, Self.coral)
        XCTAssertEqual(phone.server.paths(), [Self.question, Self.firstPicture, Self.question, Self.secondPicture])
        task.cancel()
        await task.value
    }

    @MainActor
    func testGarbageOnThePhoneMeansTheShippedLook() async throws {
        let phone = Phone()
        defer { phone.clear() }
        phone.answers("#B9A7E8FF")
        phone.server.answer(Self.firstPicture, NativeResponse(status: 200, body: LookSample.picture()))
        phone.watch.follow(ready())
        await phone.ask()
        let folder = LookFiles.folder(server: "https://one.example", account: "anna")
        phone.files.add(Data("no picture".utf8), as: LookSample.first, in: folder)
        phone.restart()
        XCTAssertEqual(phone.accent, Self.violet)
        XCTAssertNil(phone.shown.picture)
        phone.watch.follow(ready())
        await phone.ask()
        XCTAssertNotNil(phone.shown.picture, "It is fetched again")

        try Data("{".utf8).write(to: phone.files.directory.appending(path: "\(folder)/look.json"))
        phone.restart()
        XCTAssertEqual(phone.shown.palette, .shipped)
        XCTAssertNil(phone.shown.picture)
        try Data("nobody".utf8).write(to: phone.files.directory.appending(path: "last"))
        phone.restart()
        XCTAssertEqual(phone.shown.palette, .shipped)
        phone.watch.follow(ready())
        await phone.ask()
        XCTAssertEqual(phone.accent, Self.violet)
        XCTAssertNotNil(phone.shown.picture)
    }
}
