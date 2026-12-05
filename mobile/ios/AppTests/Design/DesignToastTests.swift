import XCTest
@testable import FerrexDesign

final class DesignToastTests: XCTestCase {
    /// Toasts show one at a time in arrival order; an identical toast already
    /// showing or waiting is not queued twice.
    @MainActor
    func testToastsQueueInOrderWithoutDuplicates() {
        let center = FerrexToastCenter(sleep: { _ in })
        let saved = center.show("Collection saved")
        let failed = center.show("Could not save", tone: .error)
        XCTAssertEqual(center.show("Collection saved"), saved)
        XCTAssertEqual(center.show("Could not save", tone: .error), failed)
        XCTAssertEqual(center.current?.id, saved)
        XCTAssertEqual(center.waiting.map(\.id), [failed])
        XCTAssertNotEqual(center.show("Collection saved", tone: .error), saved, "a different tone is a different toast")

        center.dismiss(saved)
        XCTAssertEqual(center.current?.id, failed)
        XCTAssertEqual(center.current?.tone, .error)
        center.dismiss(failed)
        XCTAssertEqual(center.waiting.count, 0)
        XCTAssertNotNil(center.current)
    }

    /// Expiry dismisses the toast it was started for, and only that one: a
    /// toast already dismissed, or a cancelled wait, leaves the screen alone.
    @MainActor
    func testExpiryDismissesOnlyItsOwnToast() async {
        let center = FerrexToastCenter(sleep: { _ in })
        let first = center.show("Library refreshed")
        let second = center.show("Server reachable again")
        center.dismiss(first)
        await center.expire(first)
        XCTAssertEqual(center.current?.id, second)
        await center.expire(second)
        XCTAssertNil(center.current)

        let cancelled = FerrexToastCenter(sleep: { _ in throw CancellationError() })
        let kept = cancelled.show("Signed in")
        await cancelled.expire(kept)
        XCTAssertEqual(cancelled.current?.id, kept)
    }

    /// Two notices with the same copy and different actions stay two toasts,
    /// and each runs its own action (Android shows one snackbar per notice).
    @MainActor
    func testToastsWithActionsAreNeverMerged() {
        let center = FerrexToastCenter(sleep: { _ in })
        var opened: [String] = []
        let first = center.show("Collection saved", action: FerrexStatusAction("Open") { opened.append("first") })
        let second = center.show("Collection saved", action: FerrexStatusAction("Open") { opened.append("second") })
        XCTAssertNotEqual(first, second)
        center.performAction(first)
        XCTAssertEqual(center.current?.id, second)
        center.performAction(second)
        XCTAssertEqual(opened, ["first", "second"])
    }

    /// Acting on a toast runs its action once and dismisses it; a queued
    /// toast can be withdrawn before it shows.
    @MainActor
    func testActionRunsOnceAndDismisses() {
        let center = FerrexToastCenter(sleep: { _ in })
        var reopened = 0
        let notice = center.show("Collection saved", action: FerrexStatusAction("Open") { reopened += 1 })
        let queued = center.show("Another notice")
        XCTAssertEqual(center.current?.actionLabel, "Open")
        XCTAssertEqual(center.current?.duration, FerrexToastCenter.defaultDuration)
        center.dismiss(queued)
        center.performAction(notice)
        center.performAction(notice)
        XCTAssertEqual(reopened, 1)
        XCTAssertNil(center.current)
        XCTAssertTrue(center.waiting.isEmpty)
    }
}
