import FerrexDesign
import FerrexFoundation
import SwiftUI
import UIKit
import XCTest
@testable import FerrexClient

/// The page after an episode or a film, on a real screen: where its pictures are, what it says and when it goes dark.
@MainActor
final class CutPageTests: XCTestCase {
    private func screen(_ harness: PlayerHarness, wide: Bool = true, text: DynamicTypeSize = .large) -> LookScreen {
        LookScreen(PlayerScreen(controller: harness.controller).environment(\.scenePhase, .active).dynamicTypeSize(text),
                   width: wide ? 844 : 390, height: wide ? 390 : 844)
    }

    private func layout(_ screen: LookScreen) -> CutLayout {
        let edges = screen.host.view.safeAreaInsets
        return CutLayout(size: screen.window.bounds.size, insets: .init(top: edges.top, leading: edges.left, bottom: edges.bottom,
                                                                        trailing: edges.right), aspect: 16.0 / 9, words: 56)
    }

    /// Where the film's own picture is on the screen, however SwiftUI has moved its surface.
    private func film(_ screen: LookScreen) throws -> CGRect {
        let surface = try XCTUnwrap(screen.find(PlayerSurfaceView.self))
        return surface.convert(CutLayout.fit(16.0 / 9, in: surface.bounds), to: screen.window)
    }

    private func check(_ frame: CGRect, is expected: CGRect, _ message: String, line: UInt = #line) {
        for (one, other) in [(frame.minX, expected.minX), (frame.minY, expected.minY), (frame.width, expected.width),
                             (frame.height, expected.height)] {
            XCTAssertEqual(one, other, accuracy: 1.5, "\(message): \(frame) is not \(expected)", line: line)
        }
    }

    func testBothPicturesAreWhereTheLayoutSaysAndTheFilmGrowsOutOfItsPlace() async throws {
        for wide in [true, false] {
            let harness = try await PlayerHarness.playing()
            let cut = harness.controller.cut
            let screen = screen(harness, wide: wide)
            defer { harness.controller.close(); screen.close() }
            let whole = CutLayout.fit(16.0 / 9, in: screen.window.bounds)
            try await harness.watch(0...28)
            try await harness.goToNext()
            await screen.settle(0.4)
            check(try film(screen), is: whole, "it plays on the whole screen")
            // The player has nothing to show here. This is where its picture would be.
            let surface = try XCTUnwrap(screen.find(PlayerSurfaceView.self))
            let picture = CALayer()
            picture.backgroundColor = UIColor.green.cgColor
            picture.frame = CutLayout.fit(16.0 / 9, in: surface.bounds)
            surface.layer.addSublayer(picture)

            cut.back()
            harness.pause()
            await screen.settle(0.9)
            let layout = layout(screen)
            XCTAssertEqual(layout.isTall, !wide)
            check(try film(screen), is: layout.onward, "the same surface waits on the page")
            let pixels = screen.pixels()
            func color(_ x: CGFloat, _ y: CGFloat) -> [Int] { pixels.color(x: Int(x), y: Int(y)) }
            let ending = color(layout.past.midX + 4, layout.past.midY + 4)
            XCTAssertGreaterThan(ending[2], ending[0] + 30, "the last shot is blue: \(ending)")
            let first = color(layout.past.minX + 3, layout.past.minY + 3), last = color(layout.past.maxX - 3, layout.past.maxY - 8)
            XCTAssertGreaterThan(first[2], first[0] + 20, "up to its corners: \(first)")
            XCTAssertGreaterThan(last[2], last[0] + 20, "up to its corners: \(last)")
            let next = color(layout.onward.midX, layout.onward.midY)
            XCTAssertGreaterThan(next[1], 200, "the film shows through: \(next)")
            XCTAssertLessThan(color(4, wide ? 380 : layout.past.minY - 6).max() ?? 255, 12, "black around them")

            cut.goOn()
            harness.owner.phase = .playing
            await screen.settle(0.9)
            check(try film(screen), is: whole, "back on the whole screen")
        }
    }

    func testThePictureOfTheFilmFillsItsPlaceHoweverItFillsTheScreen() {
        let size = CGSize(width: 844, height: 390), screen = CGRect(origin: .zero, size: size)
        let slot = CGRect(x: 422, y: 100, width: 310, height: 174)
        for aspect in [16.0 / 9, 2.39, 4.0 / 3] {
            for sizing in PlayerSizing.allCases {
                let picture = switch sizing {
                case .fit: CutLayout.fit(aspect, in: screen)
                case .zoom: CutLayout.fill(aspect, over: screen)
                case .stretch: screen
                }
                let move = HeldPicture.move(slot, aspect: aspect, sizing: sizing, size: size)
                let moved = CGRect(x: picture.minX * move.x + move.offset.width, y: picture.minY * move.y + move.offset.height,
                                   width: picture.width * move.x, height: picture.height * move.y)
                check(moved, is: CutLayout.fit(aspect, in: slot), "\(sizing) \(aspect)")
            }
        }
        XCTAssertEqual(HeldPicture.move(nil, aspect: 2, sizing: .fit, size: size), .init())
        check(CGRect(x: 0, y: 0, width: 1, height: 1), is: CGRect(x: 0, y: 0, width: 1, height: 1), "")
        let unknown = HeldPicture.move(slot, aspect: nil, sizing: .fit, size: size)
        XCTAssertEqual(unknown, HeldPicture.move(slot, aspect: 310.0 / 174, sizing: .fit, size: size), "until its shape is known")
    }

    func testAPageThatNobodyTouchesGoesDarkUnlessTheViewerLooksAround() async throws {
        for looksAround in [false, true] {
            let harness = try await PlayerHarness.playing(autoplay: false)
            let cut = harness.controller.cut
            cut.pace.page = .milliseconds(1_500)
            let screen = screen(harness)
            defer { harness.controller.close(); screen.close() }
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually { cut.stage == .between }
            await screen.settle(0.5)
            XCTAssertGreaterThan(brightness(screen), 6)
            if looksAround { cut.step(-1) }
            await screen.settle(3.2)
            if looksAround {
                XCTAssertGreaterThan(brightness(screen), 6, "nobody is interrupted")
            } else {
                XCTAssertLessThan(brightness(screen), 0.5, "the whole screen is dark again")
            }
            XCTAssertEqual(cut.stage, .between)
            XCTAssertEqual(harness.owner.plays.count, 1)
        }
    }

    func testThePageLooksTheSameWhateverTheNextEpisodeIsCalled() async throws {
        var pages: [LookPixels] = []
        for title in ["One", "Somebody does not come home"] {
            let next = CutShow.episode(1, 4, title, id: 2)
            let harness = try await PlayerHarness.playing([CutShow.third, next], autoplay: false)
            let screen = screen(harness)
            defer { harness.controller.close(); screen.close() }
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually { harness.controller.cut.stage == .between }
            await screen.settle(0.6)
            pages.append(await screen.still())
        }
        XCTAssertNil(pages[0].difference(from: pages[1]), "it says something about an episode that nobody has seen")
    }

    func testThePhoneStaysOnWhileAReplayRunsAndNotWhileItIsPaused() async throws {
        let harness = try await PlayerHarness.playing(autoplay: false)
        let cut = harness.controller.cut
        let screen = screen(harness)
        defer { harness.controller.close(); screen.close() }
        try await harness.watch(0...28)
        try await harness.end()
        try await playerEventually { cut.stage == .between }
        await screen.settle(0.3)
        XCTAssertFalse(UIApplication.shared.isIdleTimerDisabled, "nothing plays")
        cut.replay()
        let excerpt = try XCTUnwrap(harness.owner.excerpts.last)
        let steps: [(NativeExcerpt.Phase, Bool)] = [(.playing, true), (.paused, false), (.playing, true), (.ended, false)]
        for (phase, awake) in steps {
            excerpt.phase = phase
            await screen.settle(0.3)
            XCTAssertEqual(UIApplication.shared.isIdleTimerDisabled, awake, "\(phase)")
        }
    }

    /// Of 255, on average.
    private func brightness(_ screen: LookScreen) -> Double {
        let pixels = screen.pixels()
        var sum = 0, count = 0
        for y in stride(from: 0, to: pixels.height, by: 5) {
            for x in stride(from: 0, to: pixels.width, by: 5) {
                sum += pixels.color(x: x, y: y).max() ?? 0
                count += 1
            }
        }
        return Double(sum) / Double(max(1, count))
    }

    /// How wide the button to leave is, the one light thing below the picture.
    private func lightest(_ screen: LookScreen) -> Int {
        let pixels = screen.pixels()
        var most = 0
        for y in pixels.height / 2..<pixels.height {
            var run = 0
            for x in 0..<pixels.width {
                run = (pixels.color(x: x, y: y).min() ?? 0) > 215 ? run + 1 : 0
                most = max(most, run)
            }
        }
        return most
    }

    func testTheWayOutKeepsItsWordBelowASinglePicture() async throws {
        let small = CGSize(width: 568, height: 320)
        for (size, text) in [(small, DynamicTypeSize.large), (small, .accessibility5), (CGSize(width: 320, height: 568), .accessibility5),
                             (CGSize(width: 844, height: 390), .accessibility5)] {
            let harness = try await PlayerHarness.playing([CutShow.third])
            let screen = LookScreen(PlayerScreen(controller: harness.controller).environment(\.scenePhase, .active)
                .dynamicTypeSize(text), width: size.width, height: size.height)
            defer { harness.controller.close(); screen.close() }
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually { harness.controller.cut.stage == .rest }
            harness.controller.cut.lookBack()
            await screen.settle(0.7)
            XCTAssertEqual(harness.controller.cut.stage, .print)
            let button = CutButton("Done", icon: "checkmark", primary: true) {}.dynamicTypeSize(min(text, .accessibility2))
            let whole = UIHostingController(rootView: button).sizeThatFits(in: CGSize(width: 1_000, height: 1_000)).width
            XCTAssertGreaterThan(whole, 70)
            XCTAssertEqual(Double(lightest(screen)), Double(whole), accuracy: 4, "\(size) \(text)")
        }
    }

    func testWhatIsOnTheRightGoesBelowWhereItHasNoRoomBeside() async throws {
        for (width, beside) in [(844.0, true), (390, false)] {
            let screen = LookScreen(VStack(spacing: 0) {
                PlayerCorners {
                    Color(.sRGB, red: 1, green: 0, blue: 0).frame(width: 285, height: 50)
                    Color(.sRGB, red: 0, green: 0, blue: 1).frame(width: 212, height: 50)
                        .layoutValue(key: PlayerCorners.OnTheRight.self, value: true)
                }
                Spacer(minLength: 0)
            }.background(.black).ignoresSafeArea(), width: width, height: 500)
            defer { screen.close() }
            await screen.settle(0.2)
            let pixels = screen.pixels()
            func color(_ x: Double, _ y: Double) -> [Int] { pixels.color(x: Int(x), y: Int(y)).map { $0 > 127 ? 1 : 0 } }
            let y: Double = beside ? 0 : 58
            XCTAssertEqual(color(4, 25), [1, 0, 0])
            XCTAssertEqual(color(280, 25), [1, 0, 0])
            XCTAssertEqual(color(width - 4, y + 4), [0, 0, 1], "\(width)")
            XCTAssertEqual(color(width - 208, y + 46), [0, 0, 1], "\(width)")
            XCTAssertEqual(color(width - 216, y + 25), [0, 0, 0], "\(width)")
            XCTAssertEqual(color(width - 4, y + 54), [0, 0, 0], "\(width)")
        }
    }

    func testTheOfferAndTheStopStandInTheControls() async throws {
        for (wide, text) in [(true, DynamicTypeSize.large), (false, .accessibility3)] {
            let harness = try await PlayerHarness.playing()
            let screen = screen(harness, wide: wide, text: text)
            defer { harness.controller.close(); screen.close() }
            try await harness.watch(0...28)
            await screen.settle(0.3)
            XCTAssertTrue(harness.controller.cut.canStopHere)
            harness.controller.cut.toggleStop()
            await screen.settle(0.2)
            harness.controller.cut.toggleStop()
            harness.controller.cut.pace.offer = .seconds(20)
            try await harness.goToNext()
            await screen.settle(0.4)
            XCTAssertTrue(harness.controller.cut.offering)
            XCTAssertGreaterThan(brightness(screen), 0.5, "there is a way back")
        }
    }

    func testEveryPageFitsSmallAndLargeTextOnSmallAndLargePhones() async throws {
        let phones = [(CGSize(width: 568, height: 320), DynamicTypeSize.accessibility5), (CGSize(width: 320, height: 568), .accessibility5),
                      (CGSize(width: 956, height: 440), .xSmall), (CGSize(width: 440, height: 956), .large)]
        for (size, text) in phones {
            let harness = try await PlayerHarness.playing([CutShow.third, CutShow.nextSeason])
            let cut = harness.controller.cut
            cut.pace.patience = .milliseconds(20)
            let screen = LookScreen(PlayerScreen(controller: harness.controller).environment(\.scenePhase, .active)
                .dynamicTypeSize(text), width: size.width, height: size.height)
            defer { harness.controller.close(); screen.close() }
            try await harness.watch(0...28)
            try await harness.end()
            try await playerEventually { cut.stage == .waiting }
            await screen.settle(0.5)
            XCTAssertGreaterThan(brightness(screen), 3, "\(size) \(text)")
            cut.stay()
            cut.step(-1)
            await screen.settle(0.3)
            cut.replay()
            await screen.settle(0.5)
            XCTAssertGreaterThan(brightness(screen), 3, "\(size) \(text)")
            harness.owner.excerpts.last?.phase = .paused
            await screen.settle(0.2)
            cut.endExcerpt()
            await screen.settle(0.5)
            XCTAssertEqual(cut.stage, .between)
        }
    }
}
