import SwiftUI
import UIKit
import XCTest
@testable import FerrexClient

final class PageScrollTests: XCTestCase {
    func testPageDepthUsesTheViewportAndAllowsRoomToReverse() {
        XCTAssertEqual(PageDepth(offset: 0, height: 0), .nearTop)
        XCTAssertEqual(PageDepth(offset: -50, height: 640), .nearTop)
        XCTAssertEqual(PageDepth(offset: 320, height: 640), .nearTop)
        XCTAssertEqual(PageDepth(offset: 321, height: 640), .between)
        XCTAssertEqual(PageDepth(offset: 639, height: 640), .between)
        XCTAssertEqual(PageDepth(offset: 640, height: 640), .deep)
        XCTAssertEqual(PageDepth(offset: 320, height: 280), .deep)
        XCTAssertEqual(PageDepth(offset: .infinity, height: 400), .nearTop)
    }

    @MainActor
    func testListUsesAdjustedTopAndDropsThePreviousPage() {
        let list = UIScrollView(frame: CGRect(x: 0, y: 0, width: 380, height: 700))
        list.contentInset = UIEdgeInsets(top: 40, left: 0, bottom: 60, right: 0)
        list.contentSize = CGSize(width: 380, height: 3000)
        let page = ListViewport()
        page.attach(list)
        XCTAssertEqual(page.depth, .nearTop)
        list.contentOffset.y = 561
        XCTAssertEqual(page.depth, .deep)
        list.contentOffset.y = 360
        XCTAssertEqual(page.depth, .between)
        page.returnToTop(animated: false)
        XCTAssertEqual(list.contentOffset.y, -40, accuracy: 1)
        XCTAssertEqual(page.depth, .nearTop)
        page.attach(nil)
        list.contentOffset.y = 2000
        XCTAssertEqual(page.depth, .nearTop)
    }

    @MainActor
    func testPageAndRecycledListShowTheArrowInTheCornerOnlyWhenDeep() async throws {
        let rows = ForEach(0..<90, id: \.self) { index in
            Text("Title \(index)").frame(maxWidth: .infinity, minHeight: 64)
        }
        try await exercise(PageScrollView { LazyVStack { rows } })
        try await exercise(PageScrollView(shortcutRightInset: LibraryGripArea.width) { LazyVStack { rows } },
                           rightInset: LibraryGripArea.width)
        try await exercise(List { rows }.listBackToTop())
        try await exercise(Form { rows }.listBackToTop())
    }

    @MainActor
    private func exercise(_ content: some View, rightInset: CGFloat = 16) async throws {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = scene.map { UIWindow(windowScene: $0) } ?? UIWindow()
        // Match the shell's fixed destination bar and the lineup action bar.
        let bar: CGFloat = 60
        let host = UIHostingController(rootView: VStack(spacing: 0) { content }
            .safeAreaInset(edge: .bottom, spacing: 0) { Color.black.frame(height: bar) })
        let parent = UIViewController()
        window.rootViewController = parent
        window.isHidden = false
        defer { window.isHidden = true }
        parent.addChild(host)
        host.view.frame = CGRect(x: 0, y: 90, width: 330, height: 480)
        parent.view.addSubview(host.view)
        host.didMove(toParent: parent)
        let view = try XCTUnwrap(host.view)
        func settle() async throws {
            view.layoutIfNeeded()
            try await Task.sleep(for: .milliseconds(400))
            view.layoutIfNeeded()
        }
        func scrollView(_ view: UIView) -> UIScrollView? {
            if let scroll = view as? UIScrollView { return scroll }
            for child in view.subviews {
                if let scroll = scrollView(child) { return scroll }
            }
            return nil
        }
        try await settle()
        let scroll = try XCTUnwrap(scrollView(view))
        // SwiftUI draws the button without a dedicated UIKit hit target.
        // Sample its teal glyph inside the circle, excluding the border.
        func showsArrow() throws -> Bool {
            var bytes = [UInt8](repeating: 0, count: 32 * 32 * 4)
            try bytes.withUnsafeMutableBytes { buffer in
                let context = try XCTUnwrap(CGContext(
                    data: buffer.baseAddress, width: 32, height: 32, bitsPerComponent: 8, bytesPerRow: 128,
                    space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
                ))
                context.translateBy(x: rightInset + 40 - view.bounds.maxX, y: 56 + bar - view.bounds.maxY)
                view.layer.render(in: context)
            }
            var teal = 0
            for p in stride(from: 0, to: bytes.count, by: 4) {
                let red = Int(bytes[p])
                let green = Int(bytes[p + 1])
                let blue = Int(bytes[p + 2])
                if green - red > 45 && blue - red > 35 { teal += 1 }
            }
            return teal > 16
        }
        XCTAssertFalse(try showsArrow())
        scroll.setContentOffset(CGPoint(x: 0, y: 1400), animated: false)
        try await settle()
        XCTAssertTrue(try showsArrow(), "The shortcut takes the corner after a full screen")
        scroll.setContentOffset(CGPoint(x: 0, y: 300), animated: false)
        try await settle()
        XCTAssertTrue(try showsArrow(), "Reversing slightly keeps the shortcut")
        scroll.setContentOffset(CGPoint(x: 0, y: -scroll.adjustedContentInset.top), animated: false)
        try await settle()
        XCTAssertFalse(try showsArrow())
    }
}
