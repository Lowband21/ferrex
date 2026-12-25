import Foundation
import SwiftUI
import UIKit
import XCTest
import FerrexFoundation
@testable import FerrexClient

/// The words of the Server page, which are those that the tests of ferrex-console expect, and its
/// layout for a calm server, one with trouble, an older one and somebody who may only look.
final class ServerPageTests: XCTestCase {
    private func clock(_ now: Date, ahead: Int) throws -> ServerClock {
        let zone = try XCTUnwrap(TimeZone(secondsFromGMT: ahead * 3_600))
        return ServerClock(now: now, zone: zone) { date in
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "en_US_POSIX")
            formatter.timeZone = zone
            formatter.dateFormat = "HH:mm"
            return formatter.string(from: date)
        }
    }

    func testTimesAreSaidTheShortestWayThatIsClear() throws {
        let night = try clock(Date("2026-12-24T23:30:00Z", strategy: .iso8601), ahead: 2)
        let said: [(String, String)] = [
            ("2026-12-24T23:05:00Z", "01:05"),
            ("2026-12-24T17:42:00Z", "yesterday 19:42"),
            ("2026-12-21T10:00:00.250Z", "Monday 12:00"),
            ("2026-12-03T10:00:00Z", "3 December"),
            ("2025-01-09T10:00:00Z", "9 January 2025"),
            ("nonsense", "nonsense"),
        ]
        for (time, words) in said {
            XCTAssertEqual(night.say(time), words)
        }
        XCTAssertEqual(night.lasting("2026-12-24T22:29:00Z"), "1 hour")
        XCTAssertEqual(night.lasting("2026-12-24T23:29:01Z"), "59 seconds")
    }

    func testANoticeDoesNotCallForAnyone() {
        func said(_ weights: String...) -> String { ServerHealth(needs: weights.map { ServerNeed(weight: $0) }).summary }
        XCTAssertEqual(said(), "Everything is well.")
        XCTAssertEqual(said("notice"), "Running.")
        XCTAssertEqual(said("notice", "trouble"), "Running. One thing needs you.")
        XCTAssertEqual(said("attention", "trouble"), "Running. Two things need you.")
        XCTAssertEqual(ServerWords.needsYou(12), "12 things need you")
    }

    func testEverythingIsSaidInAFewWords() throws {
        let evening = try clock(ServerSample.now, ahead: 1)
        let health: ServerHealth = try ServerSample.read(ServerSample.health)
        XCTAssertEqual(health.about(evening), "Running for 4 days · Version 0.208.0")
        XCTAssertEqual(health.needs.last?.said(evening),
                       "Since yesterday 04:00. The disk is full. The server tries again in an hour.")

        let playback: ServerPlayback = try ServerSample.read(
            ServerSample.playback(ServerSample.anna, ServerSample.anna, ServerSample.clara))
        let anna = try XCTUnwrap(playback.watching.first)
        XCTAssertEqual(playback.summary, "2 people are watching", "One person with two screens is one person")
        XCTAssertEqual(anna.who, "Anna · Living room")
        XCTAssertEqual(anna.place, "1:12:30 of 1:57:00")
        XCTAssertEqual(try XCTUnwrap(anna.share), 0.62, accuracy: 0.01)
        XCTAssertEqual(anna.stopQuestion, "Stop Arrival?")
        XCTAssertEqual(anna.stopConsequence,
                       "Anna sees that an administrator stopped it, and can start it again in a minute.")

        let running: ServerLibraries = try ServerSample.read(ServerSample.libraries(ServerSample.scan("running")))
        let films = try XCTUnwrap(running.all.last)
        XCTAssertEqual(films.scan?.status, "Scanning, 312 of 1,204 folders")
        XCTAssertEqual(films.looksAt, "Paddington 2 (2017)")
        XCTAssertEqual(films.scan?.orders.map(\.word), ["Pause", "Stop"])
        let paused: ServerLibraries = try ServerSample.read(ServerSample.libraries(ServerSample.scan("paused")))
        XCTAssertEqual(paused.all.last?.scan?.status, "Paused at 312 of 1,204 folders")
        XCTAssertEqual(paused.all.last?.scan?.orders.map(\.word), ["Go on", "Stop"])

        let jobs: ServerJobs = try ServerSample.read(ServerSample.jobs)
        XCTAssertEqual(jobs.others(scans: true).map(\.numbers), ["6 running, 212 waiting"], "The scan is there already")
        XCTAssertEqual(jobs.others(scans: false).count, 2)
        XCTAssertEqual(jobs.failures, "14 jobs failed")
        XCTAssertEqual(jobs.failed.first?.reason, "Several titles fit the name equally well")
        let newer: ServerJobs = try ServerSample.read(ServerSample.jobs.replacingOccurrences(
            of: #""about""#, with: #""why":"The artwork does not exist any more","about""#))
        XCTAssertEqual(newer.failed.first?.reason, "The artwork does not exist any more", "A newer server has the words itself")
        XCTAssertEqual(jobs.failed.first?.about(evening), "Getting details in Films · 14 times, last 18:12")
    }

    func testTheAccountPageSaysWhatSomebodyFindsThere() {
        let said: [(AccountPermissions, String)] = [
            (.init(roles: ["admin"]), "How it is, who is watching and what it does"),
            (.init(granted: ["server:read_settings"]), "How it is, who is watching and what it does"),
            (.init(granted: ["server:manage_tasks"]), "How it is and what it does"),
            (.init(granted: ["libraries:scan"]), "Which scans are running"),
        ]
        for (rights, words) in said {
            XCTAssertEqual(ServerWords.page(rights), words)
        }
    }

    func testOnlyAnAddressThatABrowserUnderstandsIsOffered() {
        XCTAssertEqual(ServerWords.console("https://films.example")?.absoluteString, "https://films.example/")
        XCTAssertEqual(ServerWords.console("http://nas:3000/", page: "settings")?.absoluteString, "http://nas:3000/#settings")
        for other in [nil, "ferrex://server/abc", "ftp://films.example", "films.example", "https://", "https://no host", ""] {
            XCTAssertNil(ServerWords.console(other), other ?? "nil")
        }
    }

    func testOnlyWhoeverMaySetAnAddressIsToldTo() {
        XCTAssertEqual(ServerWords.noWebAddress(.init(granted: ["server:read_settings", "server:update_settings"])),
                       "This app reaches the server through a direct connection, which no browser can use. "
                           + "Open the console on a computer in its network and set the server's web address under Network. "
                           + "Then it opens from here too.")
        XCTAssertEqual(ServerWords.noWebAddress(.init(granted: ["server:read_settings"])),
                       "This app reaches the server through a direct connection, which no browser can use. "
                           + "Open the console on a computer in its network.")
    }

    func testAMissingConsoleIsSaidInWordsThatHoldBehindAProxyToo() throws {
        XCTAssertEqual(
            ServerWords.noConsole(at: try XCTUnwrap(ServerWords.console("https://films.example"))),
            "The server shows no console at https://films.example, where settings, backups, people and logs would be. "
                + "It may need an update, or a proxy in front of it may let only the apps through.")
    }

    /// Nothing is wider than the screen, also at the largest text size. Once the page is there, it asks
    /// by itself, and it looks for the console where a browser would.
    @MainActor
    func testThePageFitsForACalmServerForTroubleAndForAnOlderOne() async throws {
        let calm = ServerFakeSource()
        calm.answers(health: ServerSample.well, playback: ServerSample.playback(), libraries: ServerSample.libraries(),
                     jobs: ServerSample.idle)
        let trouble = ServerFakeSource()
        trouble.answers(playback: ServerSample.playback(ServerSample.anna, ServerSample.ben, ServerSample.clara))
        let older = ServerFakeSource()
        older.answers(health: nil, playback: #"{"watching":[]}"#, libraries: nil, jobs: nil)
        let direct = ServerFakeSource()
        direct.answers(health: ServerSample.healthAt("https://films.example.org"))
        let administrator = AccountPermissions(roles: ["admin"])
        let pages: [(String, ServerFakeSource, DynamicTypeSize, AccountPermissions)] = [
            ("calm", calm, .large, administrator), ("trouble", trouble, .large, administrator),
            ("largest-text", trouble, .accessibility5, administrator), ("older", older, .large, administrator),
            ("looks", trouble, .large, AccountPermissions(granted: ["server:read_settings"])),
            ("direct", direct, .large, administrator),
        ]
        for (name, source, text, rights) in pages {
            let site = ServerFakeSite()
            site.status = name == "older" ? 404 : 200
            let watch = ServerWatch(source: source, origin: name == "direct" ? SessionFixtures.directServer : "http://nas:3000",
                                    visit: { await site.visit($0) }, now: { ServerSample.now })
            try await draw(watch, name, site: site, text: text, rights: rights)
            XCTAssertEqual(watch.hasNoConsole, name == "older", name)
            XCTAssertEqual(Set(site.visited.map(\.absoluteString)),
                           [name == "direct" ? "https://films.example.org/" : "http://nas:3000/"], name)
            XCTAssertEqual(Set(source.json.paths()).count, 4, name)
        }
    }

    @MainActor
    private func draw(_ watch: ServerWatch, _ name: String, site: ServerFakeSite, text: DynamicTypeSize,
                      rights: AccountPermissions) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        window.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        let page = NavigationStack { ServerPageView(watch: watch, rights: rights) }
            .environment(\.scenePhase, .active)
            .environment(\.dynamicTypeSize, text)
            .preferredColorScheme(.dark)
        let host = UIHostingController(rootView: page)
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true }
        let end = ContinuousClock.now.advanced(by: .seconds(10))
        while watch.playback.known == nil || !(watch.jobs.known != nil || watch.jobs.missing)
            || site.visited.isEmpty || watch.hasNoConsole != (name == "older"), ContinuousClock.now < end {
            host.view.setNeedsLayout()
            host.view.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertNotNil(watch.playback.known, "\(name): the open page asks")
        for _ in 0..<12 {
            await Task.yield()
            host.view.setNeedsLayout()
            host.view.layoutIfNeeded()
        }
        func lists(_ view: UIView) -> [UIScrollView] {
            (view as? UIScrollView).map { [$0] } ?? view.subviews.flatMap { lists($0) }
        }
        let list = try XCTUnwrap(lists(host.view).first, name)
        XCTAssertGreaterThan(list.contentSize.height, 200, name)
        XCTAssertLessThanOrEqual(list.contentSize.width, list.bounds.width + 1, name)
    }
}
