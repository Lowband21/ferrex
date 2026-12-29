import SwiftUI
import UIKit
import FerrexDesign

extension View {
    /// Lists and forms recycle even the first row. Watch the viewport instead
    /// of relying on a particular row staying alive once it leaves the screen.
    func listBackToTop() -> some View {
        modifier(ListBackToTop())
    }
}

private struct ListBackToTop: ViewModifier {
    @State private var viewport = ListViewport()

    func body(content: Content) -> some View {
        content
            .background { ListReader(viewport: viewport).allowsHitTesting(false) }
            .modifier(BackToTop(depth: viewport.depth, scroll: viewport.returnToTop))
            .onChange(of: FerrexLook.current.palette) { viewport.placeRowsAgain() }
    }
}

@MainActor @Observable
final class ListViewport {
    private(set) var depth = PageDepth.nearTop
    @ObservationIgnored private weak var list: UIScrollView?
    @ObservationIgnored private var observation: NSKeyValueObservation?

    func attach(_ view: UIScrollView?) {
        guard let view else {
            list = nil
            observation = nil
            if depth != .nearTop { depth = .nearTop }
            return
        }
        // A toolbar or keyboard can change adjusted insets at the same offset.
        guard view !== list else { return measure() }
        list = view
        observation = view.observe(\.bounds, options: [.initial, .new]) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.measure() }
        }
    }

    private func measure() {
        guard let list else { return }
        let insets = list.adjustedContentInset
        let next = PageDepth(offset: list.contentOffset.y + insets.top,
                             height: list.bounds.height - insets.top - insets.bottom)
        if next != depth { depth = next }
    }

    /// Only a list that places its rows asks what color the lines between them have. The rows
    /// on the screen stay where they are.
    func placeRowsAgain() {
        (list as? UICollectionView)?.collectionViewLayout.invalidateLayout()
    }

    func returnToTop(animated: Bool) {
        guard let list else { return }
        list.setContentOffset(CGPoint(x: list.contentOffset.x, y: -list.adjustedContentInset.top), animated: animated)
    }
}

/// iOS 17's List has no scroll geometry callback. The background and
/// the list share bounds. Match only a list covering this background, never
/// a nested rail, another page or a window-wide "first scroll view".
private struct ListReader: UIViewRepresentable {
    let viewport: ListViewport

    func makeUIView(context: Context) -> Reader {
        let view = Reader()
        view.viewport = viewport
        return view
    }

    func updateUIView(_ view: Reader, context: Context) {
        view.setNeedsLayout()
    }

    final class Reader: UIView {
        weak var viewport: ListViewport?

        override func layoutSubviews() {
            super.layoutSubviews()
            DispatchQueue.main.async { [weak self] in
                guard let self, window != nil, !bounds.isEmpty else { return }
                // Visit each sibling branch at most once. Never search
                // through the rows of a different scroll view.
                var branch: UIView = self
                while let parent = branch.superview, !(parent is UIWindow) {
                    for sibling in parent.subviews where sibling !== branch {
                        if let list = matchingList(in: sibling) {
                            viewport?.attach(list)
                            return
                        }
                    }
                    branch = parent
                }
                viewport?.attach(nil)
            }
        }

        private func matchingList(in view: UIView) -> UIScrollView? {
            guard !view.isHidden else { return nil }
            if let list = view as? UIScrollView {
                guard list is UICollectionView,
                      list.bounds.insetBy(dx: -1, dy: -1).contains(convert(bounds, to: list)) else { return nil }
                return list
            }
            for child in view.subviews {
                if let list = matchingList(in: child) { return list }
            }
            return nil
        }
    }
}
