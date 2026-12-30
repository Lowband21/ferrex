import Foundation
import XCTest
@testable import FerrexClient

/// Which pictures of a sitting are kept and offered, and where they go on the page. No player and no screen.
final class WatchedMomentsTests: XCTestCase {
    private typealias Color = (red: Int, green: Int, blue: Int)
    private let colors: [Color] = [(200, 60, 60), (60, 200, 60), (60, 60, 200), (200, 200, 60), (60, 200, 200), (200, 60, 200)]

    private func look(_ color: (Int, Int) -> Color) throws -> MomentLook {
        var points: [UInt8] = []
        for y in 0..<MomentLook.height {
            for x in 0..<MomentLook.width {
                let color = color(x, y)
                points += [UInt8(color.red), UInt8(color.green), UInt8(color.blue), 255]
            }
        }
        return try XCTUnwrap(MomentLook(points: points))
    }

    /// Something everywhere, lighter and darker.
    private func shot(_ color: Color, darker: Int = 3) throws -> MomentLook {
        try look { x, y in
            (x / 4 + y / 4).isMultiple(of: 2) ? color : (color.red / darker, color.green / darker, color.blue / darker)
        }
    }

    // MARK: What a picture is like

    func testTheDarkACardAndACutAreNoMoments() throws {
        let black = try look { _, _ in (4, 4, 4) }
        XCTAssertTrue(black.dark)
        XCTAssertFalse(black.visible)
        XCTAssertFalse(black.isSameShot(as: black), "nobody can tell what this is")
        let words = try look { x, y in (30..<66).contains(x) && (30..<42).contains(y) ? (240, 240, 240) : (0, 0, 0) }
        XCTAssertFalse(words.dark)
        XCTAssertFalse(words.visible, "a line of text on black")
        let card = try look { x, y in (20..<76).contains(x) && (15..<57).contains(y) ? (240, 240, 240) : (0, 0, 0) }
        XCTAssertFalse(card.visible, "nothing shows near its edges")
        let intertitle = try look { x, y in
            let frame = x < 3 || x >= 93 || y < 3 || y >= 69
            let words = (12..<84).contains(x) && (20..<52).contains(y) && (y / 4).isMultiple(of: 2) && !(x / 3).isMultiple(of: 3)
            return frame || words ? (240, 240, 240) : (8, 8, 8)
        }
        XCTAssertFalse(intertitle.visible, "words with a frame around them, as in old films")
        let face = try look { x, y in
            let across = Double(x - 48) / 20, down = Double(y - 34) / 24
            return across * across + down * down < 1 ? (90 + x, 80 + y, 70) : (6, 6, 8)
        }
        XCTAssertTrue(face.visible, "somebody in the dark")
        XCTAssertFalse(face.dark)

        let red = try shot(colors[0])
        XCTAssertTrue(red.visible)
        XCTAssertFalse(red.dark)
        XCTAssertGreaterThan(red.detail, 3)
        XCTAssertTrue(red.isSameShot(as: try shot((190, 70, 60))), "somebody moved")
        XCTAssertFalse(red.isSameShot(as: try shot(colors[1])), "a cut")
        XCTAssertLessThan(try look { _, _ in (120, 120, 120) }.detail, 3)
        XCTAssertNil(MomentLook(points: [UInt8](repeating: 0, count: 12)))
    }

    // MARK: What played

    private struct Sitting {
        var reel = WatchedReel()
        var clock = 100.0

        /// From one second of the film to another, with a look at its clock after every `step` seconds of it.
        mutating func play(_ range: ClosedRange<Int>, rate: Double = 1, step: Int = 1) {
            for second in stride(from: range.lowerBound, through: range.upperBound, by: step) {
                reel.played(at: UInt64(second) * 1_000, seconds: clock, rate: rate)
                clock += Double(step) / rate
            }
        }

        mutating func keep(_ milliseconds: UInt64, _ look: MomentLook) {
            reel.keep(.init(positionMS: milliseconds, look: look, picture: Data("\(milliseconds)".utf8), aspect: 16.0 / 9))
        }
    }

    func testAPauseGoesOnAndAJumpBeginsAnotherStretch() {
        var sitting = Sitting()
        sitting.play(0...20)
        sitting.clock += 900
        sitting.play(20...30)
        sitting.play(100...120)
        sitting.play(25...40)
        sitting.play(200...240, rate: 2, step: 2)
        sitting.reel.ended(durationMS: 600_000)
        XCTAssertEqual(sitting.reel.spans, [0...40_000, 100_000...120_000, 200_000...240_000])

        var skips = Sitting()
        skips.play(0...4)
        skips.reel.played(at: 9_000, seconds: skips.clock, rate: 1)
        skips.play(10...12)
        skips.reel.ended(durationMS: 13_000)
        XCTAssertEqual(skips.reel.spans, [0...4_000, 9_000...13_000], "it played on for the last second")
    }

    func testAMomentIsOnlyOfferedForAsLongAsItPlayedOn() throws {
        var sitting = Sitting()
        sitting.play(0...52)
        sitting.play(80...100)
        sitting.reel.ended(durationMS: 100_000)
        for (index, place) in [20_000, 50_000, 86_000, 95_500, 97_000].enumerated() {
            sitting.keep(UInt64(place), try shot(colors[index]))
        }
        let moments = sitting.reel.moments(durationMS: 100_000)
        XCTAssertEqual(moments.map(\.positionMS), [20_000, 86_000, 95_500])
        XCTAssertEqual(moments.map(\.lengthMS), [6_000, 6_000, 4_500], "the last shot may come close to the end")
        XCTAssertEqual(moments.last?.picture, Data("95500".utf8))
        XCTAssertEqual(sitting.reel.moments(durationMS: 300_000).map(\.positionMS), [20_000, 86_000],
                       "somewhere in the film a moment has its whole length")
        XCTAssertFalse("\(moments[0])".contains("20000"), "a log says nothing about what was watched")
    }

    func testOpeningsCreditsAndRecapsAreLeftOut() throws {
        var sitting = Sitting()
        sitting.play(0...200)
        sitting.reel.ended(durationMS: 200_000)
        for (index, place) in [10_000, 40_000, 100_000, 160_000, 190_000].enumerated() {
            sitting.keep(UInt64(place), try shot(colors[index]))
        }
        let asides = [WatchedAside(startMS: 0, endMS: 40_000), WatchedAside(startMS: 170_000, endMS: 200_000)]
        XCTAssertEqual(sitting.reel.moments(durationMS: 200_000, leavingOut: asides).map(\.positionMS), [40_000, 100_000, 160_000])
        XCTAssertTrue(sitting.reel.moments(durationMS: 200_000, leavingOut: [.init(startMS: 0, endMS: 200_000)]).isEmpty)
    }

    func testTheMomentsStandForTheWholeSitting() throws {
        var sitting = Sitting()
        sitting.play(0...300)
        sitting.reel.ended(durationMS: 300_000)
        for second in stride(from: 5, through: 290, by: 5) {
            sitting.keep(UInt64(second) * 1_000, try shot(colors[min(5, second / 50)]))
        }
        let moments = sitting.reel.moments(durationMS: 300_000)
        XCTAssertEqual(moments.count, 6)
        XCTAssertEqual(moments.first?.positionMS, 5_000)
        XCTAssertEqual(moments.last?.positionMS, 290_000, "the ending is what the viewer comes back for")
        XCTAssertEqual(Set(moments.map { min(5, $0.positionMS / 50_000) }).count, 6, "each shows another scene")
        XCTAssertEqual(moments, moments.sorted { $0.positionMS < $1.positionMS })

        // One room for the whole film: its first and its last picture, and no filler between them.
        var room = Sitting()
        room.play(0...300)
        room.reel.ended(durationMS: 300_000)
        for second in stride(from: 5, through: 290, by: 5) { room.keep(UInt64(second) * 1_000, try shot(colors[0])) }
        XCTAssertEqual(room.reel.moments(durationMS: 300_000).map(\.positionMS), [5_000, 290_000])

        var short = Sitting()
        short.play(0...12)
        short.keep(2_000, try shot(colors[0]))
        short.keep(5_000, try shot(colors[1]))
        XCTAssertEqual(short.reel.moments(durationMS: nil).map(\.positionMS), [5_000])
        XCTAssertTrue(WatchedReel().moments(durationMS: 300_000).isEmpty)
    }

    func testWhatThereIsToSeeDependsOnTheFilm() throws {
        // Drawn in flat colors: every shot has little detail.
        func soft(_ color: Color) throws -> MomentLook {
            try look { x, y in (x / 4 + y / 4).isMultiple(of: 2) ? color : (color.red, color.green - 8, color.blue) }
        }
        var drawn = Sitting()
        drawn.play(0...100)
        drawn.reel.ended(durationMS: 100_000)
        for (index, place) in [10_000, 40_000, 80_000].enumerated() { drawn.keep(UInt64(place), try soft(colors[index])) }
        XCTAssertLessThan(try soft(colors[0]).detail, WatchedReel.rich)
        XCTAssertEqual(drawn.reel.moments(durationMS: 100_000).map(\.positionMS), [10_000, 40_000, 80_000])
        drawn.keep(90_000, try look { _, y in (100 + y / 8, 100 + y / 8, 100 + y / 8) })
        XCTAssertEqual(drawn.reel.takes.count, 3, "a plain sky stands for nothing")

        // Among shots full of detail the same one is a fade.
        var full = Sitting()
        full.play(0...100)
        full.reel.ended(durationMS: 100_000)
        for (index, place) in [10_000, 30_000, 50_000, 80_000].enumerated() { full.keep(UInt64(place), try shot(colors[index])) }
        full.keep(92_000, try soft(colors[4]))
        XCTAssertEqual(full.reel.takes.count, 5)
        XCTAssertEqual(full.reel.moments(durationMS: 100_000).last?.positionMS, 80_000)
        XCTAssertTrue(full.reel.wants(96_000, durationMS: 9_000_000), "a better one may follow it")
        XCTAssertFalse(full.reel.wants(86_000, durationMS: 9_000_000))
    }

    func testALongSittingKeepsABoundedNumberOfPicturesFromAllOfIt() throws {
        var sitting = Sitting()
        let looks = try colors.map { try shot($0) }
        for second in stride(from: 10, through: 7_200, by: 10) {
            sitting.keep(UInt64(second) * 1_000, looks[second / 10 % 6])
        }
        let places = sitting.reel.takes.map { Int($0.positionMS / 1_000) }
        XCTAssertEqual(places.count, WatchedReel.capacity)
        XCTAssertEqual(places.first, 10)
        XCTAssertEqual(Array(places.suffix(4)), [7_170, 7_180, 7_190, 7_200])
        let gaps = zip(places, places.dropFirst()).map { $1 - $0 }
        XCTAssertLessThan(gaps.max() ?? 0, 7_200 / WatchedReel.capacity * 4, "no part of it is forgotten")

        XCTAssertFalse(sitting.reel.wants(10_000, durationMS: 7_260_000))
        XCTAssertFalse(sitting.reel.wants(7_204_000, durationMS: 7_600_000), "there is one from four seconds ago")
        XCTAssertTrue(sitting.reel.wants(7_204_000, durationMS: 7_260_000), "near the end they come closer together")
    }

    // MARK: Where they go

    private let wide: [(CGSize, CutLayout.Insets)] = [
        (CGSize(width: 568, height: 320), .init()),
        (CGSize(width: 667, height: 375), .init()),
        (CGSize(width: 844, height: 390), .init(leading: 47, bottom: 21, trailing: 47)),
        (CGSize(width: 874, height: 402), .init(top: 20, leading: 62, bottom: 20, trailing: 62)),
        (CGSize(width: 956, height: 440), .init(leading: 62, bottom: 21, trailing: 0)),
    ]
    private let tall: [(CGSize, CutLayout.Insets)] = [
        (CGSize(width: 320, height: 568), .init(top: 20)),
        (CGSize(width: 390, height: 844), .init(top: 47, bottom: 34)),
        (CGSize(width: 440, height: 956), .init(top: 62, bottom: 34)),
    ]
    private let aspects = [4.0 / 3, 16.0 / 9, 2.39, 9.0 / 16]

    func testOnAWideScreenBothPicturesMeetInTheMiddle() throws {
        for (size, insets) in wide {
            for aspect in aspects {
                let layout = CutLayout(size: size, insets: insets, aspect: aspect, words: 56)
                let name = "\(size) \(aspect)"
                XCTAssertFalse(layout.isTall)
                XCTAssertEqual(layout.past.size, layout.onward.size, name)
                XCTAssertEqual(layout.past.maxX, size.width / 2, accuracy: 0.01, name)
                XCTAssertEqual(layout.onward.minX, size.width / 2, accuracy: 0.01, name)
                XCTAssertEqual(layout.past.minY, layout.onward.minY, name)
                XCTAssertEqual(layout.past.width / layout.past.height, aspect, accuracy: 0.01, "\(name): nothing is cut off")
                XCTAssertGreaterThan(layout.past.height, 90, name)
                let before = try XCTUnwrap(layout.before)
                XCTAssertGreaterThanOrEqual(before.minX, max(insets.leading, insets.trailing) - 0.01, "\(name): behind the camera")
                XCTAssertGreaterThanOrEqual(before.width, 44, name)
                XCTAssertLessThanOrEqual(before.maxX, layout.past.minX, name)
                XCTAssertGreaterThanOrEqual(layout.past.minY, insets.top + 48 - 0.01, "\(name): under the buttons")
                XCTAssertLessThanOrEqual(layout.past.maxY + 56, size.height - max(8, insets.bottom) + 0.01, "\(name): no room for the words")
            }
        }
    }

    func testOnATallScreenWhatIsOverIsAboveWhatComes() {
        for (size, insets) in tall {
            for aspect in aspects {
                for words in [56.0, 110] {
                    let layout = CutLayout(size: size, insets: insets, aspect: aspect, words: words)
                    let name = "\(size) \(aspect) \(words)"
                    XCTAssertTrue(layout.isTall)
                    XCTAssertNil(layout.before)
                    XCTAssertEqual(layout.past.size, layout.onward.size, name)
                    XCTAssertEqual(layout.past.minX, layout.onward.minX, name)
                    XCTAssertEqual(layout.past.midX, size.width / 2, accuracy: 0.01, name)
                    XCTAssertEqual(layout.past.width / layout.past.height, aspect, accuracy: 0.01, "\(name): nothing is cut off")
                    XCTAssertGreaterThanOrEqual(layout.past.minY, insets.top + 48 - 0.01, name)
                    XCTAssertEqual(layout.past.maxY + words, layout.onward.minY, accuracy: 0.01, name)
                    XCTAssertLessThanOrEqual(layout.onward.maxY + words, size.height - max(8, insets.bottom) + 0.01, name)
                }
            }
        }
    }

    func testNoScreenAndNoPictureMakesASizeThatCannotBe() {
        for size in [CGSize.zero, CGSize(width: 40, height: 30), CGSize(width: 30, height: 60)] {
            for aspect: Double in [0, -.infinity, .nan, 0.001, 900] {
                let layout = CutLayout(size: size, insets: .init(top: 20, leading: 20, bottom: 20, trailing: 20), aspect: aspect, words: 200)
                let single = CutLayout.single(size: size, insets: .init(), aspect: aspect, words: 200)
                for frame in [layout.past, layout.onward, layout.before ?? .zero, single] {
                    XCTAssertGreaterThanOrEqual(frame.size.width, 0)
                    XCTAssertGreaterThanOrEqual(frame.size.height, 0)
                    XCTAssertTrue([frame.minX, frame.minY, frame.width, frame.height].allSatisfy(\.isFinite), "\(size) \(aspect)")
                }
            }
        }
    }

    func testOnePictureAloneLeavesRoomForItsWords() {
        for (size, insets) in wide + tall {
            for aspect in aspects {
                let picture = CutLayout.single(size: size, insets: insets, aspect: aspect, words: 80)
                XCTAssertEqual(picture.width / picture.height, aspect, accuracy: 0.01)
                XCTAssertGreaterThanOrEqual(picture.minX, max(insets.leading, insets.trailing) - 0.01)
                XCTAssertGreaterThanOrEqual(picture.minY, insets.top)
                XCTAssertLessThanOrEqual(picture.maxY + 80, size.height - max(8, insets.bottom) + 0.01)
            }
        }
    }

    func testNothingBelowTheHeaderCoversAnythingElse() {
        let offer = CGSize(width: 285, height: 50), large = CGSize(width: 400, height: 68), note = CGSize(width: 190, height: 29)
        let stop = CGSize(width: 212, height: 50), largeStop = CGSize(width: 312, height: 50)
        for (width, left, right, y) in [
            (706.0, [offer], stop, 0.0), (370, [offer], stop, 58), (647, [large], largeStop, 76), (355, [large], largeStop, 76),
            // It goes below both only if both are in its way.
            (370, [offer, note], stop, 95), (420, [offer, note], stop, 58), (706, [offer, note], stop, 0), (370, [], stop, 0),
            (370, [.zero], stop, 0), (370, [.zero, offer], stop, 58), (505, [offer], stop, 0), (504, [offer], stop, 58),
        ] as [(CGFloat, [CGSize], CGSize, CGFloat)] {
            let places = CutLayout.corners(width: width, left: left, right: right)
            XCTAssertEqual(places.right, CGRect(origin: CGPoint(x: width - right.width, y: y), size: right), "\(width) \(left)")
            XCTAssertEqual(places.left.map(\.size), left)
            let shown = (places.left + [places.right]).filter { !$0.isEmpty }
            for (index, one) in shown.enumerated() {
                for other in shown[(index + 1)...] {
                    XCTAssertFalse(one.insetBy(dx: -3.9, dy: -3.9).intersects(other.insetBy(dx: -3.9, dy: -3.9)), "\(one) \(other)")
                }
            }
        }
        let alone = CutLayout.corners(width: 370, left: [offer, .zero, note], right: .zero)
        XCTAssertEqual(alone.left.map(\.minY), [0, 58, 58], "nothing leaves no gap")
        XCTAssertTrue(alone.right.isEmpty)
    }

    func testAMoveTakesEveryCornerToItsPlace() {
        let screen = CGRect(x: 0, y: 0, width: 844, height: 390), slot = CGRect(x: 422, y: 90, width: 320, height: 180)
        for aspect in aspects {
            for whole in [CutLayout.fit(aspect, in: screen), CutLayout.fill(aspect, over: screen)] {
                let to = CutLayout.fit(aspect, in: slot)
                XCTAssertEqual(whole.width / whole.height, aspect, accuracy: 0.001)
                XCTAssertTrue(slot.insetBy(dx: -0.01, dy: -0.01).contains(to))
                let move = CutLayout.Move(whole, to: to)
                XCTAssertEqual(whole.minX * move.x + move.offset.width, to.minX, accuracy: 0.01)
                XCTAssertEqual(whole.minY * move.y + move.offset.height, to.minY, accuracy: 0.01)
                XCTAssertEqual(whole.maxX * move.x + move.offset.width, to.maxX, accuracy: 0.01)
                XCTAssertEqual(whole.maxY * move.y + move.offset.height, to.maxY, accuracy: 0.01)
                XCTAssertEqual(move.x, move.y, accuracy: 0.001, "it keeps its shape")
            }
        }
        XCTAssertEqual(CutLayout.Move(.zero, to: slot), .init())
        XCTAssertTrue(CutLayout.fill(2.39, over: screen).insetBy(dx: -0.01, dy: -0.01).contains(screen))
    }
}
