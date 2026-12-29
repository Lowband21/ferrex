import CoreGraphics
import SwiftUI
import UIKit
import XCTest
@testable import FerrexDesign

final class DesignRenderTests: XCTestCase {
    /// Every component lays out and renders at the default text size and at
    /// the largest accessibility size, inside the theme root.
    @MainActor
    func testComponentCatalogRendersAtDefaultAndLargestText() throws {
        let image = FerrexDecodedImage(cgImage: try makeImage(), scale: 1)
        for size in [DynamicTypeSize.large, .accessibility5] {
            let renderer = ImageRenderer(content: DesignCatalog(image: image)
                .fixedSize(horizontal: false, vertical: true)
                .ferrexTheme()
                .environment(\.dynamicTypeSize, size)
                .frame(width: 390))
            renderer.proposedSize = ProposedViewSize(width: 390, height: nil)
            renderer.scale = 1
            let rendered = try XCTUnwrap(renderer.cgImage, "catalog did not render at \(size)")
            XCTAssertEqual(rendered.width, 390)
            XCTAssertGreaterThan(rendered.height, 600, "catalog collapsed at \(size)")
        }
    }

    /// The theme root hosts in a window with toasts and the default image
    /// source, and grows with Dynamic Type instead of clipping.
    @MainActor
    func testThemeRootHostsAndGrowsWithDynamicType() throws {
        let image = FerrexDecodedImage(cgImage: try makeImage(), scale: 1)
        let toasts = FerrexToastCenter(sleep: { _ in })
        toasts.show("Collection saved", action: FerrexStatusAction("Open") {})
        var heights: [CGFloat] = []
        for size in [DynamicTypeSize.large, .accessibility3] {
            let host = UIHostingController(rootView: FerrexThemeRoot(toasts: toasts) {
                DesignCatalog(image: image).fixedSize(horizontal: false, vertical: true)
            }
            .environment(\.dynamicTypeSize, size))
            let fitted = host.sizeThatFits(in: CGSize(width: 390, height: CGFloat.greatestFiniteMagnitude))
            XCTAssertGreaterThan(fitted.height, 0)
            heights.append(fitted.height)
            host.view.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
            host.view.layoutIfNeeded()
        }
        XCTAssertGreaterThan(heights[1], heights[0], "larger text must grow the layout")
    }

    /// Nothing in the catalog keeps a color when the look changes while it is on the screen.
    @MainActor
    func testTheCatalogFollowsAnotherLook() async throws {
        let image = FerrexDecodedImage(cgImage: try makeImage(CGColor(red: 0.4, green: 0.4, blue: 0.4, alpha: 1)), scale: 1)
        let screen = LookScreen(FerrexThemeRoot { ScrollView { DesignCatalog(image: image) } })
        defer { screen.close() }
        await screen.settle()
        let scroll = try XCTUnwrap(screen.scrolls().max { $0.contentSize.height < $1.contentSize.height })
        for place in stride(from: 0, to: scroll.contentSize.height, by: 700) {
            scroll.contentOffset.y = place
            await screen.settle(0.2)
            let before = screen.pixels()
            screen.change(to: LookSample.red, nil)
            await screen.settle(0.5)
            XCTAssertNil(screen.pixels().leftovers(of: before), "at \(place)")
            screen.change(to: .shipped, nil)
        }
    }

    /// A title takes its color from the look, and stands where the system would put its own.
    @MainActor
    func testATitleFollowsTheLookInThePlaceOfTheSystemsOwn() async {
        let title = "Roles & permissions"
        let pages = [AnyView(Color.black.navigationTitle(title).navigationBarTitleDisplayMode(.inline)),
                     AnyView(Color.black.ferrexPageTitle(title))]
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            var white: [LookPixels] = []
            var red: [LookPixels] = []
            for page in pages {
                let screen = LookScreen(NavigationStack { page }.preferredColorScheme(.dark))
                defer { screen.close() }
                screen.window.traitOverrides.preferredContentSizeCategory = size
                screen.change(to: FerrexPalette(["color.browse.text": FerrexARGB(0xFFFF_FFFF)]), nil)
                await screen.settle()
                white.append(await screen.still())
                XCTAssertEqual(screen.find(UINavigationBar.self)?.topItem?.title, title, "The next page tells where it goes back to")
                screen.change(to: LookSample.red, nil)
                red.append(await screen.still())
            }
            XCTAssertNil(white[1].difference(from: white[0]))
            XCTAssertNotNil(red[1].difference(from: white[1]))
            XCTAssertNil(red[1].leftovers(of: white[1]))
        }
    }

    /// Lists and forms of the system are black and gray in every look.
    @MainActor
    func testAListAndAFormStandOnTheGroundsOfTheLook() async {
        let rows = Section("Section") {
            Text("Row")
            Toggle("Switch", isOn: .constant(true)).toggleStyle(.ferrex)
            Text("A ground of its own").listRowBackground(Color.white)
        }
        for list in [AnyView(FerrexList { rows }), AnyView(FerrexForm { rows })] {
            let screen = LookScreen(list.foregroundStyle(.ferrex(.text)).preferredColorScheme(.dark), height: 300)
            defer { screen.close() }
            await screen.settle()
            for palette in [FerrexPalette.shipped, LookSample.red, .shipped] {
                screen.change(to: palette, nil)
                let pixels = await screen.still()
                XCTAssertGreaterThan(pixels.share(of: palette[.canvas]), 0.3)
                XCTAssertGreaterThan(pixels.share(of: palette[.drawer]), 0.15)
                XCTAssertGreaterThan(pixels.share(of: FerrexARGB(0xFFFF_FFFF)), 0.08)
            }
        }
    }

    private func makeImage(_ color: CGColor = CGColor(red: 0.52, green: 0.78, blue: 0.78, alpha: 1)) throws -> CGImage {
        let context = try XCTUnwrap(CGContext(data: nil, width: 32, height: 48, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpaceCreateDeviceRGB(),
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(color)
        context.fill(CGRect(x: 0, y: 0, width: 32, height: 48))
        return try XCTUnwrap(context.makeImage())
    }
}

/// Every public component in its states, on fixture data only.
private struct DesignCatalog: View {
    let image: FerrexDecodedImage

    var body: some View {
        VStack(alignment: .leading, spacing: FerrexSpace.lg) {
            CatalogTypography()
            CatalogCards(image: image)
            CatalogControls()
            CatalogStatus()
        }
        .padding(.vertical, FerrexSpace.lg)
        .background(.ferrex(.canvas))
    }
}

private struct CatalogTypography: View {
    var body: some View {
        VStack(alignment: .leading, spacing: FerrexSpace.xs) {
            ForEach(FerrexTextRole.allCases, id: \.self) { role in
                Text("Theater plate").ferrexFont(role)
            }
            ForEach(FerrexTokenSize.allCases, id: \.self) { size in
                Text("Token").ferrexFont(.token(size))
            }
            FerrexSectionHeader("Continue watching", subtitle: "3 items", action: FerrexHeaderAction("See all") {})
            FerrexSectionHeader("Cast", style: .section)
        }
    }
}

private struct CatalogCards: View {
    let image: FerrexDecodedImage

    private struct Item {
        let id: String
        let title: String
    }

    private let items = [Item(id: "a", title: "Arrival"), Item(id: "b", title: "Dune"), Item(id: "a", title: "Arrival")]

    var body: some View {
        VStack(alignment: .leading, spacing: FerrexSpace.md) {
            FerrexShelf("Recently added", railKey: "recent", items: items, id: { $0.id }) { item, occurrence in
                FerrexPosterCard(title: occurrence.semanticLabel(item.title), subtitle: "2016", metadata: "1h 56m",
                                 artwork: FerrexArtworkRequest(key: item.id, kind: .poster),
                                 state: FerrexMediaCardState(progress: 0.3, progressLabel: "1h left", watchState: .inProgress),
                                 reservesTitleLines: true) {}
                    .frame(width: FerrexPosterMetrics.compactWidth)
            }
            HStack(alignment: .top, spacing: FerrexSpace.cardGap) {
                FerrexPosterCard(title: "No poster", artwork: nil, layout: .denseGrid,
                                 state: FerrexMediaCardState(isEnabled: false))
                FerrexArtworkPhaseView(phase: .loaded(image, stale: true), kind: .poster, accessibilityLabel: "Poster")
                FerrexArtworkPhaseView(phase: .pending(stale: false), kind: .poster)
                FerrexArtworkPhaseView(phase: .failed(reason: "Server error", stale: true), kind: .poster)
            }
            FerrexBackdropCard(title: "Severance", subtitle: "S2 E4", artwork: FerrexArtworkRequest(key: "s", kind: .still),
                               state: FerrexMediaCardState(progress: 0.6, progressLabel: "22 min left"),
                               playLabel: "Resume", onOpen: {}, onPlay: {})
            FerrexArtworkPhaseView(phase: .loaded(image, stale: false), kind: .backdrop)
            HStack {
                FerrexProgressStrip(fraction: 0.45, label: "Dune progress")
                FerrexWatchIndicator(.watched)
                FerrexWatchIndicator(.inProgress)
                FerrexWatchIndicator(.unwatched)
                FerrexCountBadge(3)
                FerrexCountBadge(250)
                FerrexLoadingIndicator()
            }
        }
    }
}

private struct CatalogControls: View {
    @State private var text = "ferrex.example"
    @State private var secret = ""

    var body: some View {
        VStack(alignment: .leading, spacing: FerrexSpace.md) {
            HStack(spacing: 0) {
                FerrexIconButton(.home, label: "Home", isSelected: true, selectionStyle: .rule) {}
                FerrexIconButton(.search, label: "Search", isSelected: true, selectionStyle: .wash) {}
                FerrexIconButton(.play, label: "Play", tone: .play) {}
                FerrexIconButton(.close, label: "Remove", tone: .destructive) {}
                FerrexIconButton(.more, label: "More") {}.disabled(true)
            }
            HStack {
                FerrexActionButton("Play", icon: .play, role: .play) {}
                FerrexActionButton("Retry", icon: .refresh, role: .retry) {}
                FerrexActionButton("Reset", role: .destructiveReset) {}
                FerrexActionButton("Later", role: .secondary) {}.disabled(true)
            }
            FerrexListRow("Server", subtitle: "ferrex.example", icon: .status, value: "Online", accessory: .disclosure) {}
            FerrexListRow("Home", icon: .home, accessory: .checkmark, isSelected: true) {}
            FerrexListRow("Sign out", icon: .account, tone: .destructive) {}
            FerrexListRow("Version", value: "0.47.0")
            FerrexDivider()
            FerrexPillBar {
                FerrexFilterPill("Movies", isSelected: true, count: 12) {}
                FerrexFilterPill("Series", isSelected: false) {}
                FerrexFilterPill("Unwatched", isSelected: false) {}.disabled(true)
            }
            FerrexTextField("Server", text: $text, prompt: "Address", icon: .status, message: .hint("Your server's address"))
                .keyboardType(.URL)
            FerrexTextField("Password", text: $secret, isSecure: true, message: .error("Enter your password"))
            FerrexField("Code", isFocused: true) {
                TextField("Code", text: $text)
            }
        }
    }
}

private struct CatalogStatus: View {
    var body: some View {
        VStack(alignment: .leading, spacing: FerrexSpace.md) {
            ForEach(FerrexStatusTone.allCases, id: \.self) { tone in
                FerrexStatusBand("Library status", message: "Showing cached items.", tone: tone,
                                 isLoading: tone == .retry, action: FerrexStatusAction("Retry", role: .retry) {})
            }
            FerrexStateView(.empty, title: "Nothing here", message: "Add a library on the server.")
                .frame(height: 220)
            FerrexStateView(.error, title: "Could not load", action: FerrexStatusAction("Retry", icon: .refresh, role: .retry) {})
                .frame(height: 220)
            FerrexStateView(.loading, title: "Loading").frame(height: 160)
            FerrexStateView(.offline, title: "Offline").frame(height: 160)
            FerrexToastView(toast: toast, onAction: {}, onClose: {})
            FerrexSheet("Save collection", subtitle: "3 items", onClose: {}) {
                Text("Name")
            }
            .frame(height: 200)
        }
    }

    private var toast: FerrexToast {
        let center = FerrexToastCenter(sleep: { _ in })
        let id = center.show("Collection saved", tone: .primary, action: FerrexStatusAction("Open") {})
        return center.current ?? FerrexToast(id: id, message: "Collection saved", tone: .primary, actionLabel: "Open",
                                             duration: FerrexToastCenter.defaultDuration)
    }
}
