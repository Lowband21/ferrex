import SwiftUI
import UIKit
import XCTest
@testable import FerrexDesign

final class DesignPaletteTests: XCTestCase {
    /// `withOpacity` replaces alpha and packs it the way Compose's
    /// `copy(alpha =)` does: `(alpha * 255 + 0.5)`, clamped.
    func testOpacityReplacesAlphaAndRoundsLikeCompose() {
        let muted = FerrexARGB(0xFFB3_C0C2)
        XCTAssertEqual(muted.withOpacity(0.5), FerrexARGB(0x80B3_C0C2))
        XCTAssertEqual(muted.withOpacity(0.24), FerrexARGB(0x3DB3_C0C2))
        XCTAssertEqual(FerrexARGB(0x80B3_C0C2).withOpacity(1), muted)
        XCTAssertEqual(muted.withOpacity(2).alpha, 0xFF)
        XCTAssertEqual(muted.withOpacity(-1).alpha, 0)
    }

    /// Android's header divider is `Muted.copy(alpha = .24f).compositeOver(Canvas)`;
    /// the expected value was computed with Compose's compositeOver arithmetic.
    func testCompositeMatchesComposeCompositeOver() {
        XCTAssertEqual(FerrexColorRole.headerDivider.argb, FerrexARGB(0xFF32_3B40))
        let background = FerrexARGB(0xFF0A_1117)
        XCTAssertEqual(FerrexARGB(0x0012_3456).composited(over: background), background)
        XCTAssertEqual(FerrexARGB(0xFF12_3456).composited(over: background), FerrexARGB(0xFF12_3456))
    }

    /// Roles Android derives from tokens keep the token's color with the
    /// recipe's alpha.
    func testDerivedRolesApplyAndroidAlphas() {
        XCTAssertEqual(FerrexColorRole.outline.argb, FerrexARGB(0x80B3_C0C2))
        XCTAssertEqual(FerrexColorRole.scrim.argb, FerrexARGB(0xCC0A_1117))
        XCTAssertEqual(FerrexColorRole.disabledContent.argb, FerrexARGB(0x6BF2_F2EB))
        XCTAssertEqual(FerrexColorRole.disabledContainer.argb, FerrexARGB(0x0DF2_F2EB))
        XCTAssertEqual(FerrexColorRole.drawerScrim.argb.alpha, 120)
    }

    /// The scheme roles hold the values Android's production theme produces:
    /// its preview-token lookups fall back to the browse identity outside the
    /// debug preview host (IMG-06).
    func testSchemeRolesMatchAndroidProductionValues() {
        let expected: [(FerrexSchemeRole, UInt32)] = [
            (.primary, 0xFF85_C6C8), (.onPrimary, 0xFF0A_1117),
            (.background, 0xFF0A_1117), (.onBackground, 0xFFF2_F2EB),
            (.surface, 0xFF10_2129), (.onSurface, 0xFFF2_F2EB), (.onSurfaceVariant, 0xFFB3_C0C2),
            (.secondary, 0xFFB3_C0C2), (.outline, 0x80B3_C0C2), (.scrim, 0xCC0A_1117),
        ]
        for (role, argb) in expected {
            XCTAssertEqual(role.argb, FerrexARGB(argb), "\(role)")
        }
        XCTAssertEqual(FerrexStatusTone.primary.colors.content, FerrexARGB(0xFFF2_F2EB))
    }

    /// Every role's SwiftUI color carries its ARGB channels in sRGB.
    func testEveryRoleConvertsToItsSRGBComponents() {
        for role in FerrexColorRole.allCases {
            var red: CGFloat = 0, green: CGFloat = 0, blue: CGFloat = 0, alpha: CGFloat = 0
            XCTAssertTrue(UIColor(role.color).getRed(&red, green: &green, blue: &blue, alpha: &alpha), "\(role)")
            let argb = role.argb
            XCTAssertEqual(red, CGFloat(argb.red) / 255, accuracy: 0.002, "\(role)")
            XCTAssertEqual(green, CGFloat(argb.green) / 255, accuracy: 0.002, "\(role)")
            XCTAssertEqual(blue, CGFloat(argb.blue) / 255, accuracy: 0.002, "\(role)")
            XCTAssertEqual(alpha, CGFloat(argb.alpha) / 255, accuracy: 0.002, "\(role)")
        }
    }

    /// Text and controls stay readable on the dark canvas: primary text meets
    /// WCAG AAA, secondary text, accent and status colors meet AA, and so does
    /// the content color on each filled scheme role.
    func testForegroundRolesMeetContrastOnTheirBackgrounds() {
        let pairs: [(FerrexColorRole, FerrexColorRole, Double)] = [
            (.text, .canvas, 7), (.text, .drawer, 7), (.textPrimary, .background, 7),
            (.muted, .canvas, 4.5), (.muted, .drawer, 4.5), (.textMuted, .canvas, 4.5),
            (.accent, .canvas, 4.5), (.error, .canvas, 4.5), (.textSecondary, .surface, 4.5),
        ]
        for (foreground, background, minimum) in pairs {
            XCTAssertGreaterThanOrEqual(contrast(foreground.argb, background.argb), minimum, "\(foreground) on \(background)")
        }
        let filled: [(FerrexSchemeRole, FerrexSchemeRole)] = [
            (.onPrimary, .primary), (.onPrimaryContainer, .primaryContainer),
            (.onError, .error), (.onErrorContainer, .errorContainer), (.onSurface, .surface),
        ]
        for (foreground, background) in filled {
            XCTAssertGreaterThanOrEqual(contrast(foreground.argb, background.argb), 4.5, "\(foreground) on \(background)")
        }
        XCTAssertGreaterThanOrEqual(contrast(FerrexColorRole.canvas.argb, FerrexColorRole.playAction.argb), 4.5)
    }

    /// WCAG 2 contrast ratio of two opaque colors.
    private func contrast(_ first: FerrexARGB, _ second: FerrexARGB) -> Double {
        func luminance(_ color: FerrexARGB) -> Double {
            func linear(_ channel: UInt8) -> Double {
                let value = Double(channel) / 255
                return value <= 0.03928 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(color.red) + 0.7152 * linear(color.green) + 0.0722 * linear(color.blue)
        }
        let (a, b) = (luminance(first), luminance(second))
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }
}
