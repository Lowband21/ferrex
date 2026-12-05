import XCTest
@testable import FerrexDesign

final class DesignComponentStateTests: XCTestCase {
    /// A card speaks title, copy and badges in Android's order, skipping blank
    /// and repeated parts, with "Unavailable" when it cannot open.
    func testCardLabelJoinsCopyAndBadgesInAndroidOrder() {
        let state = FerrexMediaCardState(progress: 1.4, progressLabel: "42 min left", watchState: .inProgress)
        XCTAssertEqual(state.progress, 1)
        XCTAssertEqual(state.accessibilityLabel(title: "Dune", subtitle: "2021", metadata: " ", artworkLabels: ["Pending"]),
                       "Dune. 2021. In progress. 42 min left. Pending")
        let unavailable = FerrexMediaCardState(watchState: .watched, isEnabled: false)
        XCTAssertEqual(unavailable.badges(artworkLabels: ["Missing artwork", "Missing artwork"]),
                       ["Watched", "Missing artwork", "Unavailable"])
        XCTAssertEqual(FerrexMediaCardState(progress: -0.2).progress, 0)
        XCTAssertNil(FerrexMediaCardState().progress)
        XCTAssertNil(FerrexMediaCardState(progress: .nan).progress, "0/0 progress is no progress, never NaN")
        XCTAssertNil(FerrexMediaCardState(progress: .infinity).progress)
        XCTAssertEqual(FerrexMediaCardState().accessibilityLabel(title: "Arrival", subtitle: "Arrival", metadata: nil), "Arrival")
    }

    /// Repeated ids in a rail get distinct, stable render keys and spoken
    /// labels, as Android's rail identity resolver assigns them.
    func testRailOccurrencesKeepRepeatedItemsDistinct() {
        let occurrences = FerrexRailOccurrence.assign(railKey: "continue", itemIDs: ["a", "b", "a", "a"])
        XCTAssertEqual(occurrences.map(\.renderKey), ["a", "b", "a#2", "a#3"])
        XCTAssertEqual(occurrences.map(\.occurrence), [0, 0, 1, 2])
        XCTAssertEqual(occurrences[0].semanticLabel("Dune"), "Dune")
        XCTAssertEqual(occurrences[2].semanticLabel("Dune"), "Dune, duplicate 2")
        XCTAssertEqual(Set(occurrences.map(\.renderKey)).count, occurrences.count)
    }

    /// Status tones apply Android's recipe: scheme role plus the tone's alpha.
    func testStatusTonesApplyAndroidRecipes() {
        let primary = FerrexStatusTone.primary.colors
        XCTAssertEqual(primary.container, FerrexARGB(0x331B_343C))
        XCTAssertEqual(primary.border, FerrexARGB(0xB885_C6C8))
        XCTAssertEqual(primary.accent, FerrexColorRole.accent.argb)
        XCTAssertEqual(FerrexStatusTone.secondary.colors.border, FerrexARGB(0xA6B3_C0C2))
        XCTAssertEqual(FerrexStatusTone.destructiveReset.colors.container, FerrexARGB(0x7A7F_1D1D))
        XCTAssertEqual(FerrexStatusTone.staleOffline.colors.accent, FerrexColorRole.textMuted.argb)
        XCTAssertEqual(FerrexStatusTone.error.colors.content, FerrexColorRole.textPrimary.argb)
        for tone in FerrexStatusTone.allCases {
            XCTAssertLessThan(tone.colors.container.alpha, 0xFF, "\(tone) bands stay translucent")
        }
    }

    /// Field chrome: disabled is muted, an error outranks focus, focus is accent.
    func testFieldChromeRanksErrorAboveFocus() {
        XCTAssertEqual(FerrexFieldChrome(isFocused: false, message: nil).underline, .slateLine)
        XCTAssertEqual(FerrexFieldChrome(isFocused: true, message: .hint("Address")).underline, .accent)
        let error = FerrexFieldChrome(isFocused: true, message: .error("Enter a server address"))
        XCTAssertEqual(error.underline, .error)
        XCTAssertEqual(error.label, .error)
        XCTAssertEqual(error.message, .error)
        XCTAssertEqual(FerrexFieldChrome(isFocused: true, message: .error("x"), isEnabled: false).underline, .slateLine)
        XCTAssertEqual(FerrexFieldMessage.error("Bad").text, "Bad")
    }

    /// Control colors: selection tints standard controls accent, roles keep
    /// their color family, and disabled controls fall back to muted.
    func testControlColorsFollowRoleSelectionAndAvailability() {
        XCTAssertEqual(FerrexControlTone.standard.foreground(isSelected: false, isEnabled: true), .text)
        XCTAssertEqual(FerrexControlTone.standard.foreground(isSelected: true, isEnabled: true), .accent)
        XCTAssertEqual(FerrexControlTone.play.foreground(isSelected: false, isEnabled: true), .playAction)
        XCTAssertEqual(FerrexControlTone.destructive.foreground(isSelected: true, isEnabled: false), .disabledMuted)
        XCTAssertEqual(FerrexActionRole.destructiveReset.foreground, .error)
        XCTAssertEqual(FerrexActionRole.retry.tone, .retry)
        XCTAssertEqual(FerrexActionRole.play.foreground, .playAction)
        XCTAssertEqual(FerrexFilterPill.foreground(isSelected: true, isEnabled: true), .accent)
        XCTAssertEqual(FerrexFilterPill.foreground(isSelected: false, isEnabled: true), .muted)
        XCTAssertEqual(FerrexMediaCardLayout.denseGrid.titleLines, 1)
        XCTAssertEqual(FerrexMediaCardLayout.rail.copyLines, 2)
    }
}
