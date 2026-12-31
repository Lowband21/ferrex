import FerrexConnectFfi
import FerrexDesign
import FerrexFoundation
import SwiftUI
import UIKit
import XCTest
@testable import FerrexClient

/// What the viewer can choose about a film while it plays, on a real screen.
@MainActor
final class FilmChoicesTests: XCTestCase {
    private func list(_ sources: [FilmSource]) -> some View {
        FilmSources(sources: sources, choose: { _ in }).tint(.ferrex(.accent)).preferredColorScheme(.dark)
    }

    /// The button is there without a single quality, too.
    func testTheControlAppearsAsSoonAsThereIsSomethingToChoose() async throws {
        func controls(_ sources: [FilmSource]) async throws -> LookPixels {
            let harness = PlayerHarness()
            harness.owner.film = NativeFilmView(details: [], scale: nil, sources: sources)
            harness.controller.play(PlayerHarness.request(start: .fromBeginning))
            try await playerEventually { harness.owner.plays.count == 1 }
            harness.owner.position = PlaybackPosition(seconds: 61, duration: 3_300, playing: false)
            harness.owner.phase = .paused
            try await playerEventually { harness.controller.status == .paused }
            let screen = LookScreen(PlayerScreen(controller: harness.controller).environment(\.scenePhase, .active))
            defer { harness.controller.close(); screen.close() }
            await screen.settle(0.8)
            return await screen.still()
        }
        let nothing = try await controls([]), again = try await controls([]), several = try await controls(SourceSample.all)
        XCTAssertNil(again.difference(from: nothing))
        XCTAssertNotNil(several.difference(from: nothing))
    }

    func testTheListMarksTheOneThatPlays() async throws {
        let accent = FerrexPalette.shipped[.accent]
        /// The lines of the screen with something in the accent.
        func lines(_ playing: Int?) async -> [Int] {
            let screen = LookScreen(list(SourceSample.all.enumerated().map { index, one in
                FilmSource(file: one.file, name: one.name, cut: one.cut, about: one.about, plays: index == playing, trouble: one.trouble)
            }))
            defer { screen.close() }
            await screen.settle(0.3)
            let pixels = await screen.still()
            return (0..<pixels.height).filter { y in
                (0..<pixels.width).contains { x in
                    let color = pixels.color(x: x, y: y)
                    return abs(color[0] - Int(accent.red)) + abs(color[1] - Int(accent.green)) + abs(color[2] - Int(accent.blue)) < 60
                }
            }
        }
        let none = await lines(nil)
        XCTAssertEqual(none, [])
        var last = 0
        for playing in SourceSample.all.indices {
            let mark = await lines(playing)
            let first = try XCTUnwrap(mark.first, "row \(playing)")
            XCTAssertGreaterThan(first, last + 20, "row \(playing) has a mark of its own")
            last = try XCTUnwrap(mark.last)
            XCTAssertLessThan(last - first, 30, "and no other row has one")
        }
    }

    func testTheListIsAsHighAsItsRowsAndScrollsWhereItHasLessRoom() {
        func height(_ sources: [FilmSource], room: Double, text: DynamicTypeSize = .large) -> Double {
            UIHostingController(rootView: list(sources).dynamicTypeSize(text)).sizeThatFits(in: CGSize(width: 370, height: room)).height
        }
        let two = height(Array(SourceSample.all.prefix(2)), room: 500), three = height(SourceSample.all, room: 500)
        XCTAssertGreaterThan(two, 88)
        XCTAssertGreaterThanOrEqual(three, two + 44)
        XCTAssertLessThan(three, 250)
        for (room, text) in [(120.0, DynamicTypeSize.large), (70, .large), (120, .accessibility5), (500, .accessibility5)] {
            XCTAssertLessThanOrEqual(height(SourceSample.all, room: room, text: text), room, "\(room) \(text)")
        }
    }

    func testTheSourcesStandAboveTheQualitiesAndBesideThemOnALowScreen() {
        let scale = FilmScale(steps: [
            FilmStep(quality: .p720, name: "720p", about: nil, rate: "4", at: 300, plays: false),
            FilmStep(quality: .original, name: "Original", about: "4K HDR", rate: "62", at: 900, plays: true),
        ], connection: nil, chosen: .auto)
        func height(_ sources: [FilmSource], low: Bool) -> Double {
            let film = NativeFilmView(details: [], scale: scale, sources: sources)
            let choices = FilmChoices(film: film, low: low, pick: { _ in }, choose: { _ in })
            let room = low ? CGSize(width: 640, height: 150) : CGSize(width: 362, height: 500)
            return UIHostingController(rootView: choices).sizeThatFits(in: room).height
        }
        XCTAssertGreaterThan(height(SourceSample.all, low: false), height([], low: false) + 130)
        XCTAssertGreaterThan(height(SourceSample.all, low: true), 110)
        XCTAssertLessThanOrEqual(height(SourceSample.all, low: true), 150)
    }

    /// Three of them fit above the time bar of a phone held sideways, with the line of qualities as wide as it needs to be.
    func testALowScreenShowsThreeSourcesAtOnce() {
        let scale = FilmScale(steps: [
            FilmStep(quality: .p480, name: "480p", about: nil, rate: "1.5", at: 100, plays: false),
            FilmStep(quality: .original, name: "Original", about: "4K HDR", rate: "62", at: 900, plays: true),
        ], connection: nil, chosen: .auto)
        let film = NativeFilmView(details: [], scale: scale, sources: SourceSample.all)
        for width in [639.0, 722] {
            let choices = FilmChoices(film: film, low: true, pick: { _ in }, choose: { _ in })
            let size = UIHostingController(rootView: choices).sizeThatFits(in: CGSize(width: width, height: 800))
            XCTAssertLessThanOrEqual(size.height, 200, "\(width)")
            XCTAssertLessThanOrEqual(size.width, width)
        }
    }

    /// The name is what the viewer agrees to.
    func testALongNameIsNeverCutOffInTheOffer() {
        func height(_ name: String, _ text: DynamicTypeSize) -> Double {
            let panel = PlayerFailurePanel(failure: .refused("No"), title: "Heat", canRetry: true,
                                           offer: FilmSource(file: "", name: name, about: ""), retry: {}, close: {})
            return UIHostingController(rootView: panel.dynamicTypeSize(text)).sizeThatFits(in: CGSize(width: 390, height: 800)).height
        }
        // One below the other in each pair, so that only another line of the name makes a difference.
        XCTAssertGreaterThan(height("Uncle Bob", .accessibility3), height("Bo", .accessibility3) + 20)
        XCTAssertGreaterThan(height("Everybody at the end of the street", .large), height("Everybody at the end", .large) + 15)
    }
}
