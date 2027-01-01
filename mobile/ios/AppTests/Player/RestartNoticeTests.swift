import XCTest
import FerrexRemoteCoreFfi
@testable import FerrexClient

@MainActor
final class RestartNoticeTests: XCTestCase {
    func testAnotherRunOfTheServerIsARestart() {
        let notice = RestartNotice()
        notice.answered("one", together: false)
        notice.answered("one", together: false)
        XCTAssertNil(notice.words)

        notice.begun()
        XCTAssertEqual(notice.words, "The server is restarting…")
        // It still answers for a moment.
        notice.answered("one", together: false)
        XCTAssertTrue(notice.ongoing)
        notice.answered("two", together: false)
        XCTAssertEqual(notice.words, "The server restarted.")
        XCTAssertFalse(notice.ongoing)

        // Another account or server has nothing to do with this one.
        notice.forget()
        XCTAssertNil(notice.words)
        notice.answered("three", together: false)
        XCTAssertNil(notice.words)
    }

    func testARestartLongAgoIsNoNews() {
        let notice = RestartNotice()
        let now = ContinuousClock.now
        notice.answered("one", together: false, at: now)
        notice.answered("two", together: false, at: now + .seconds(900))
        XCTAssertNil(notice.words)
        notice.answered("three", together: false, at: now + .seconds(960))
        XCTAssertEqual(notice.words, "The server restarted.")
    }

    func testAPartySaysWhatBecameOfIt() {
        let notice = RestartNotice()
        notice.answered("one", together: true)
        notice.begun()
        notice.answered("two", together: true)
        XCTAssertEqual(notice.words, "The server is restarting…", "the party is not back yet")
        notice.party(.kept, music: false)
        XCTAssertEqual(notice.words, "The server restarted. You are still watching together.")
        notice.party(.lost, music: false)
        XCTAssertEqual(notice.words,
                       "The server restarted, and that ended the watch party. This screen goes on by itself.")

        // The seat was refused. The party says why, and the server is back.
        notice.begun()
        notice.settled()
        XCTAssertEqual(notice.words, "The server is restarting…")
        notice.answered("three", together: true)
        notice.settled()
        XCTAssertNil(notice.words)
    }
}
