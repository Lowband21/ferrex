import SwiftUI
import UIKit
import XCTest
@testable import FerrexDesign

final class DesignLayoutTests: XCTestCase {
    /// The dense phone grid fits whole columns and rows the way Android's
    /// `DenseLibraryGridSpec` does, and never reports zero columns.
    func testDenseGridFitsColumnsAndRows() {
        let grid = FerrexDenseGridSpec.phone
        XCTAssertEqual(grid.columns(for: 390), 3)
        XCTAssertEqual(grid.columns(for: 844), 8)
        XCTAssertEqual(grid.columns(for: 0), 1)
        XCTAssertEqual(grid.columns(for: .infinity), 1)
        XCTAssertEqual(grid.visibleRows(for: 620), 11)
        XCTAssertEqual(grid.visibleRows(for: 10), 0)
        XCTAssertEqual(grid.height(forRows: 0), 12)
        XCTAssertEqual(grid.height(forRows: 3), 12 + 48 * 3 + 8 * 2)
        XCTAssertGreaterThanOrEqual(grid.minimumInteractiveSize, 44)
    }

    /// Portrait phones fit three poster columns; short windows shrink artwork
    /// (more columns); larger text widens cards (fewer columns) and stacks the
    /// detail identity, as Android's layout policy does with font scale.
    func testLayoutPolicyTradesColumnsForTextScale() {
        let portrait = FerrexLayoutPolicy(width: 390, height: 844, textScale: 1)
        XCTAssertEqual(portrait.columns(), 3)
        XCTAssertEqual(portrait.railCardWidth(), (390 - 20) / 3, accuracy: 0.001)
        XCTAssertFalse(portrait.stacksDetailIdentity)
        XCTAssertFalse(portrait.showsInlineSynopsis)

        let landscape = FerrexLayoutPolicy(width: 844, height: 390, textScale: 1)
        XCTAssertTrue(landscape.isShortHeight)
        XCTAssertEqual(landscape.columns(), 7)
        XCTAssertEqual(landscape.detailPosterWidth, 88)

        let largeText = FerrexLayoutPolicy(width: 390, height: 844, textScale: 2)
        XCTAssertEqual(largeText.columns(), 1)
        XCTAssertEqual(largeText.railCardWidth(), 390, accuracy: 0.001)
        XCTAssertTrue(largeText.stacksDetailIdentity)
        XCTAssertEqual(FerrexLayoutPolicy(width: 390, height: 844, textScale: 0.8).textScale, 1)

        let tablet = FerrexLayoutPolicy(width: 1180, height: 820, textScale: 1)
        XCTAssertEqual(tablet.columns(), 9)
        XCTAssertEqual(tablet.railCardWidth(), (1180 - 80) / 9, accuracy: 0.001)
        XCTAssertEqual(tablet.columns(wide: true), 3)
        XCTAssertTrue(tablet.showsInlineSynopsis)
        // One column wider than the cap keeps bounded artwork.
        XCTAssertEqual(FerrexLayoutPolicy(width: 230, height: 844, textScale: 1).railCardWidth(), 196, accuracy: 0.001)
    }

    /// Reduce Motion removes animation; otherwise the shipped durations apply.
    func testReduceMotionRemovesAnimation() {
        XCTAssertNil(FerrexMotion.animation(.surface, reduceMotion: true))
        XCTAssertNil(FerrexMotion.animation(.posterReveal, reduceMotion: true))
        XCTAssertNotNil(FerrexMotion.animation(.surface, reduceMotion: false))
        XCTAssertEqual(FerrexMotionKind.focus.seconds, 0.12, accuracy: 0.0001)
        XCTAssertEqual(FerrexMotionKind.posterReveal.seconds, 0.18, accuracy: 0.0001)
    }

    /// Decorative containers are square; only dialogs, pickers and pills round.
    func testDecorativeContainersAreSquare() {
        XCTAssertEqual(FerrexRadius.card, 0)
        XCTAssertGreaterThan(FerrexRadius.dialogPicker, 0)
        XCTAssertEqual(FerrexPosterMetrics.aspectRatio, 2.0 / 3.0, accuracy: 0.0001)
    }

    /// Every icon names a symbol iOS 17 ships.
    func testEveryIconNamesASystemSymbol() {
        for icon in FerrexIcon.allCases {
            XCTAssertNotNil(UIImage(systemName: icon.systemName), "\(icon) -> \(icon.systemName)")
        }
    }
}
