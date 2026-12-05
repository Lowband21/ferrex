import CoreText
import SwiftUI
import UIKit
import XCTest
@testable import FerrexDesign

final class DesignTypographyTests: XCTestCase {
    /// The typeface comes from the bundled Inter file, not a system substitute.
    func testTypefaceRegistersBundledInter() {
        guard case .bundled(let family, let postScriptName) = FerrexTypeface.availability else {
            return XCTFail("Inter did not load: \(FerrexTypeface.availability)")
        }
        XCTAssertEqual(family, FerrexTypeface.familyName)
        XCTAssertTrue(postScriptName.hasPrefix("Inter"), postScriptName)
    }

    /// Weights set Inter's `wght` axis directly, including Android's 550, and
    /// the optical size stays at Android's default instead of following size.
    func testWeightsSetTheVariableAxesLikeAndroid() throws {
        XCTAssertEqual(FerrexTypeface.weightAxis, 0x7767_6874)
        XCTAssertEqual(FerrexTypeface.opticalSizeAxis, 0x6F70_737A)
        for weight in [FerrexWeight.regular, FerrexWeight.medium, FerrexWeight.mediumSemibold, FerrexWeight.semibold, FerrexWeight.bold] {
            let font = try XCTUnwrap(FerrexTypeface.ctFont(size: 24, weight: weight))
            XCTAssertEqual(CTFontCopyFamilyName(font) as String, "Inter", "weight \(weight)")
            XCTAssertEqual(CTFontGetSize(font), 24)
            XCTAssertEqual(try axisValue(font, FerrexTypeface.weightAxis), weight, accuracy: 0.5, "wght at \(weight)")
            XCTAssertEqual(try axisValue(font, FerrexTypeface.opticalSizeAxis), FerrexTypeface.opticalSize, accuracy: 0.5, "opsz at \(weight)")
        }
        XCTAssertEqual(try axisValue(XCTUnwrap(FerrexTypeface.ctFont(size: 12, weight: 1200)), FerrexTypeface.weightAxis), 900, accuracy: 0.5)
    }

    /// The font's OFL licence ships beside it for the notices screen.
    func testFontLicenceShipsWithTheFont() throws {
        let licence = try FerrexTypeface.licence()
        XCTAssertEqual(licence.family, "Inter")
        XCTAssertTrue(licence.text.contains("SIL Open Font License, Version 1.1"))
        XCTAssertTrue(licence.text.contains("The Inter Project Authors"))
    }

    /// The 8 pt and 10 pt token sizes render at the 11 pt floor by default,
    /// while sizes at or above it keep their design size.
    @MainActor
    func testFloorRaisesSubElevenPointSizesAtTheDefaultSetting() {
        XCTAssertEqual(FerrexDynamicType.legibilityFloor, 11)
        XCTAssertEqual(resolved(.token(.min), .large).pointSize, 11, accuracy: 0.01)
        XCTAssertEqual(resolved(.token(.micro), .large).pointSize, 11, accuracy: 0.01)
        XCTAssertEqual(resolved(.token(.small), .large).pointSize, 12, accuracy: 0.01)
        XCTAssertEqual(resolved(FerrexTextRole.labelSmall.style, .large).pointSize, 11, accuracy: 0.01)
        XCTAssertEqual(resolved(FerrexTextRole.cardTitle.style, .large).pointSize, 12, accuracy: 0.01)
        XCTAssertEqual(resolved(FerrexTextRole.bodyLarge.style, .large).pointSize, 16, accuracy: 0.01)
        XCTAssertEqual(resolved(FerrexTextRole.displayLarge.style, .large).pointSize, 48, accuracy: 0.01)
    }

    /// No Dynamic Type setting, Extra Small included, renders any role or
    /// token size below the floor.
    @MainActor
    func testNoSettingRendersBelowTheFloor() {
        for size in DynamicTypeSize.allCases {
            for style in allStyles {
                XCTAssertGreaterThanOrEqual(resolved(style, size).pointSize, FerrexDynamicType.legibilityFloor - 0.001,
                                            "\(style) at \(size)")
            }
        }
    }

    /// Larger settings never shrink text, and accessibility sizes grow it well
    /// past the default.
    @MainActor
    func testSizesGrowMonotonicallyWithDynamicType() {
        for style in allStyles {
            let sizes = DynamicTypeSize.allCases.map { resolved(style, $0).pointSize }
            for (smaller, larger) in zip(sizes, sizes.dropFirst()) {
                XCTAssertLessThanOrEqual(smaller, larger + 0.001, "\(style)")
            }
            XCTAssertGreaterThan(resolved(style, .accessibility5).pointSize, resolved(style, .large).pointSize, "\(style)")
        }
        XCTAssertGreaterThan(resolved(FerrexTextRole.bodyLarge.style, .accessibility5).pointSize, 24)
        XCTAssertGreaterThan(resolved(.token(.min), .accessibility5).pointSize, 16.5)
        XCTAssertEqual(FerrexDynamicType.textScale(.large), 1, accuracy: 0.001)
        XCTAssertGreaterThan(FerrexDynamicType.textScale(.accessibility3), 1.5)
    }

    /// Line height and tracking keep the style's proportions as it scales.
    @MainActor
    func testLineHeightAndTrackingScaleWithSize() {
        let style = FerrexTextRole.displayLarge.style
        let large = resolved(style, .accessibility2)
        XCTAssertEqual(large.lineHeight / large.pointSize, 56.0 / 48.0, accuracy: 0.0001)
        XCTAssertEqual(large.tracking / large.pointSize, -0.8 / 48.0, accuracy: 0.0001)
        let floored = resolved(.token(.min), .large)
        XCTAssertEqual(floored.lineHeight, 11 * (11.0 / 8.0), accuracy: 0.01)
        XCTAssertGreaterThan(FerrexTypeface.naturalLineHeight(size: 16, weight: FerrexWeight.regular), 16)
    }

    /// Bold Text moves every weight up the axis, capped at its maximum.
    @MainActor
    func testBoldTextRaisesWeightWithinTheAxis() {
        XCTAssertEqual(FerrexTypography.weight(FerrexWeight.regular, boldText: true), FerrexWeight.semibold)
        XCTAssertEqual(FerrexTypography.weight(800, boldText: true), 900)
        XCTAssertEqual(FerrexTypography.weight(FerrexWeight.mediumSemibold, boldText: false), 550)
        XCTAssertEqual(resolved(FerrexTextRole.cardTitle.style, .large, boldText: true).weight, 750)
    }

    @MainActor
    private func resolved(_ style: FerrexTypeStyle, _ size: DynamicTypeSize, boldText: Bool = false) -> FerrexResolvedType {
        FerrexTypography.resolve(style, dynamicTypeSize: size, boldText: boldText)
    }

    private var allStyles: [FerrexTypeStyle] {
        FerrexTextRole.allCases.map(\.style) + FerrexTokenSize.allCases.map { FerrexTypeStyle.token($0) }
    }

    /// A variation axis's value in a font, or the axis default when the font
    /// does not list it (Core Text may omit axes left at their default).
    private func axisValue(_ font: CTFont, _ axis: UInt32) throws -> Double {
        let variation = (CTFontCopyVariation(font) as NSDictionary?) ?? [:]
        if let value = variation[NSNumber(value: axis)] as? NSNumber {
            return value.doubleValue
        }
        let axes = try XCTUnwrap(CTFontCopyVariationAxes(font) as? [[String: Any]], "Inter has no variation axes")
        let match = try XCTUnwrap(axes.first { ($0[kCTFontVariationAxisIdentifierKey as String] as? NSNumber)?.uint32Value == axis },
                                  "Inter has no axis \(axis)")
        return try XCTUnwrap(match[kCTFontVariationAxisDefaultValueKey as String] as? NSNumber).doubleValue
    }
}
