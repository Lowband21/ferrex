import SwiftUI
import UIKit
import XCTest
import os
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

    /// Every color token, by its name, its shipped value and the role that shows it.
    private static let tokens: [(name: String, shipped: UInt32, role: FerrexColorRole)] = [
        ("color.accent", 0xFF85_C6C8, .accent), ("color.background", 0xFF05_0A12, .background),
        ("color.browse.badge_line", 0xFF52_656B, .badgeLine), ("color.browse.canvas", 0xFF0A_1117, .canvas),
        ("color.browse.card", 0xFF11_1B23, .card), ("color.browse.card_line", 0xFF29_3C44, .cardLine),
        ("color.browse.details_action", 0xFF1B_343C, .detailsAction), ("color.browse.drawer", 0xFF10_2129, .drawer),
        ("color.browse.header", 0xFF08_1116, .header), ("color.browse.header_cell", 0xFF11_1D25, .headerCell),
        ("color.browse.header_chosen", 0xFF2B_4852, .headerChosen), ("color.browse.header_context", 0xFF0D_171E, .headerContext),
        ("color.browse.header_rule", 0xFF33_434C, .headerRule), ("color.browse.line", 0xFF30_454B, .line),
        ("color.browse.muted", 0xFFB3_C0C2, .muted), ("color.browse.on_play_action", 0xFFF2_F2EB, .onPlayAction),
        ("color.browse.panel", 0xFF14_232A, .panel), ("color.browse.play_action", 0xFFB7_7A53, .playAction),
        ("color.browse.progress", 0xFF85_C6C8, .progress), ("color.browse.raised", 0xFF22_343B, .raised),
        ("color.browse.sign_in", 0xFF28_5E68, .signIn), ("color.browse.text", 0xFFF2_F2EB, .text),
        ("color.browse.track", 0xFF33_464B, .track), ("color.browse.unseen", 0xFF8D_9A9D, .unseen),
        ("color.poster.fallback", 0xFF1E_293B, .posterFallback), ("color.poster.scrim", 0xCC02_0617, .posterScrim),
        ("color.private.violet", 0xFFA7_8BFA, .privateViolet), ("color.private.violet_dim", 0xFF31_2E81, .privateVioletDim),
        ("color.signal.blue", 0xFF38_BDF8, .signalBlue), ("color.signal.cyan_dim", 0xFF16_4E63, .signalCyanDim),
        ("color.slate.black", 0xFF02_0617, .slateBlack), ("color.slate.elevated", 0xFF17_2033, .slateElevated),
        ("color.slate.line", 0xFF33_4155, .slateLine), ("color.slate.surface", 0xFF11_1827, .slateSurface),
        ("color.status.error", 0xFFFB_7185, .error), ("color.status.error_dim", 0xFF7F_1D1D, .errorDim),
        ("color.status.success", 0xFF34_D399, .success), ("color.status.warning", 0xFFFB_BF24, .warning),
        ("color.surface", 0xFF0B_1220, .surface), ("color.text.muted", 0xFF94_A3B8, .textMuted),
        ("color.text.primary", 0xFFF8_FAFC, .textPrimary), ("color.text.secondary", 0xFFCB_D5E1, .textSecondary),
        ("color.wash.focus", 0x3338_BDF8, .focusWash), ("color.wash.violet", 0x2EA7_8BFA, .violetWash),
    ]

    func testEveryTokenHasARoleThatFollowsALook() {
        XCTAssertEqual(FerrexPalette(), .shipped)
        var look: [String: FerrexARGB] = ["color.from.a.newer.server": FerrexARGB(0xFF00_0000)]
        for (index, token) in Self.tokens.enumerated() {
            XCTAssertEqual(FerrexPalette.shipped[token.role], FerrexARGB(token.shipped), token.name)
            look[token.name] = FerrexARGB(0xFF40_0000 + UInt32(index))
        }
        let palette = FerrexPalette(look)
        for (index, token) in Self.tokens.enumerated() {
            XCTAssertEqual(palette[token.role], FerrexARGB(0xFF40_0000 + UInt32(index)), token.name)
        }
        XCTAssertEqual(palette[.outline], palette[.muted].withOpacity(0.5))
        XCTAssertEqual(palette[.disabledContent], palette[.text].withOpacity(0.42))
        XCTAssertEqual(palette[.drawerScrim], FerrexPalette.shipped[.drawerScrim])
        let derived: Set<FerrexColorRole> = [.outline, .scrim, .headerDivider, .selectionWash, .disabledContent,
                                             .disabledContainer, .disabledMuted, .drawerScrim]
        XCTAssertEqual(derived.union(Self.tokens.map(\.role)), Set(FerrexColorRole.allCases))
    }

    /// Whoever read a color hears that it changed, and only then.
    @MainActor
    func testWhoeverReadAColorHearsOfAnotherLook() {
        let look = FerrexLook()
        let changes = OSAllocatedUnfairLock(initialState: 0)
        func read() {
            withObservationTracking { _ = look.palette[.accent] } onChange: { changes.withLock { $0 += 1 } }
        }
        read()
        look.show(.shipped)
        look.show(picture: nil)
        XCTAssertEqual(changes.withLock { $0 }, 0)
        look.show(FerrexPalette(["color.accent": FerrexARGB(0xFFB9_A7E8)]))
        XCTAssertEqual(changes.withLock { $0 }, 1)
        XCTAssertEqual(look.palette[.accent], FerrexARGB(0xFFB9_A7E8))
        read()
        look.show(.shipped)
        XCTAssertEqual(changes.withLock { $0 }, 2)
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
