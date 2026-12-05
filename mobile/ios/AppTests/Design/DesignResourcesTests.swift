import SwiftUI
import UIKit
import XCTest
@testable import FerrexDesign

final class DesignResourcesTests: XCTestCase {
    /// FerrexDesign's resource bundle ships inside the app and every font its
    /// manifest lists registers.
    func testBundledFontManifestResolvesAndRegisters() throws {
        let fonts = try FerrexBundledFonts.manifest()
        XCTAssertEqual(try FerrexBundledFonts.register().map(\.lastPathComponent), fonts)
    }

    /// Shipped color tokens are ARGB: alpha is the high byte.
    func testTokenColorsDecodeAsARGB() {
        var red: CGFloat = 0, green: CGFloat = 0, blue: CGFloat = 0, alpha: CGFloat = 0
        XCTAssertTrue(UIColor(Color(ferrexARGB: 0x80FF_4000)).getRed(&red, green: &green, blue: &blue, alpha: &alpha))
        XCTAssertEqual(alpha, CGFloat(0x80) / 255, accuracy: 0.002)
        XCTAssertEqual(red, 1, accuracy: 0.002)
        XCTAssertEqual(green, CGFloat(0x40) / 255, accuracy: 0.002)
        XCTAssertEqual(blue, 0, accuracy: 0.002)
    }
}
