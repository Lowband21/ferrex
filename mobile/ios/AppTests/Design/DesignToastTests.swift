import XCTest
@testable import FerrexDesign

final class DesignToastTests: XCTestCase {
    @MainActor
    func testFeedbackQueuesAlertsAndKeepsRecoveryWithoutRepeatingDismissedReports() {
        var retries = 0
        let retry = FerrexStatusAction("Retry") { retries += 1 }
        let save = FerrexFeedback("Save failed", subject: "one", action: retry)
        let other = FerrexFeedback("Save failed", subject: "two")
        let toast = FerrexFeedback("Check the connection", kind: .warningToast)
        let reports = [toast, save, other]
        var history = FeedbackHistory()
        XCTAssertEqual(history.next(in: reports)?.key, save.key)
        history.dismiss(save.key)
        history.reconcile(reports.map(\.key))
        XCTAssertEqual(history.next(in: reports)?.key, other.key)
        history.dismiss(other.key)
        XCTAssertNil(history.next(in: reports))
        XCTAssertEqual(history.recoverable(in: reports).map(\.key), [save.key])
        XCTAssertEqual(retries, 0)
        history.review(save.key)
        history.next(in: reports)?.action?.perform()
        XCTAssertEqual(retries, 1)
        history.dismiss(save.key)
        history.reconcile([toast.key])
        XCTAssertEqual(history.next(in: reports)?.key, save.key)
    }

    @MainActor
    func testReviewingAWarnedActionKeepsTheLiveChoiceAvailable() {
        var attempts = 0
        let report = FerrexFeedback("Can’t refresh", kind: .warningToast,
                                    action: FerrexStatusAction("Retry") { attempts += 1 })
        var history = FeedbackHistory()
        history.dismiss(report.key)
        XCTAssertNil(history.next(in: [report]))
        history.review(report.key)
        XCTAssertEqual(history.next(in: [report])?.key, report.key)
        history.dismiss(report.key)
        XCTAssertEqual(attempts, 0)
        XCTAssertNil(history.next(in: [report]))
        history.reconcile([])
        XCTAssertTrue(history.recoverable(in: [report]).isEmpty)
    }

    @MainActor
    func testToastUsesTheCurrentActionAndAnOldDismissalCannotHideTheNextOne() {
        var selected = ""
        let center = FerrexToastCenter(sleep: { _ in })
        let first = center.enqueue("A title", tone: .retry, actionLabel: "Retry", duration: .seconds(8))
        let second = center.show("Newer")
        let current = FerrexFeedback("A title", kind: .warningToast,
                                     action: FerrexStatusAction("Retry") { selected = "current" },
                                     onDismiss: { selected = "closed" })
        center.respond(to: first, report: current, perform: true)
        center.respond(to: first, report: current, perform: false)
        XCTAssertEqual(selected, "current")
        XCTAssertEqual(center.current?.id, second)
    }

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
