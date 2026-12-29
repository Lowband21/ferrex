import FerrexDesign
import SwiftUI

/// Report only crossings, so scrolling doesn't rebuild a page for every pixel.
enum PageDepth: Equatable {
    case nearTop, between, deep

    init(offset: CGFloat, height: CGFloat) {
        guard height > 0, height.isFinite, offset.isFinite else { self = .nearTop; return }
        if offset >= height { self = .deep }
        else if offset <= height * 0.5 { self = .nearTop }
        else { self = .between }
    }
}

/// A single vertical page. Keep the page's own reader, position binding and
/// horizontal rails intact. The outer content is the anchor, including any
/// status, heading and padding above the first item.
struct PageScrollView<Content: View>: View {
    private let reader: ScrollViewProxy?
    private let content: Content
    private let willReturnToTop: (() -> Void)?
    private let shortcutRightInset: CGFloat
    @State private var depth = PageDepth.nearTop
    @Namespace private var start

    init(_ reader: ScrollViewProxy? = nil, shortcutRightInset: CGFloat = 16,
         willReturnToTop: (() -> Void)? = nil, @ViewBuilder content: () -> Content) {
        self.shortcutRightInset = shortcutRightInset
        self.willReturnToTop = willReturnToTop
        self.reader = reader
        self.content = content()
    }

    var body: some View {
        if let reader { page(reader) }
        else { ScrollViewReader { page($0) } }
    }

    private func page(_ proxy: ScrollViewProxy) -> some View {
        ScrollView {
            content
                .id(start)
                .onGeometryChange(for: PageDepth.self) { frame in
                    let viewport = frame.bounds(of: .scrollView) ?? .zero
                    return PageDepth(offset: viewport.minY, height: viewport.height)
                } action: { depth = $0 }
        }
        .modifier(BackToTop(depth: depth, rightInset: shortcutRightInset) { animated in
            willReturnToTop?()
            withAnimation(animated ? .easeOut(duration: 0.28) : nil) {
                proxy.scrollTo(start, anchor: .top)
            }
        })
    }
}

struct BackToTop: ViewModifier {
    let depth: PageDepth
    var rightInset: CGFloat = 16
    let scroll: (_ animated: Bool) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.layoutDirection) private var direction
    @State private var shown = false

    func body(content: Content) -> some View {
        // Let the last row clear the button without changing the scroll
        // extent when the button appears or disappears.
        content
            .contentMargins(.bottom, 72, for: .scrollContent)
            .overlay(alignment: direction == .rightToLeft ? .bottomLeading : .bottomTrailing) { button }
    }

    private var button: some View {
        Button { scroll(!reduceMotion) } label: {
            Image(ferrexIcon: .backToTop)
                .font(.system(size: 21, weight: .medium))
                .foregroundStyle(ShellPalette.accent)
                .frame(width: 48, height: 48)
                .background(ShellPalette.bar, in: Circle())
                .overlay { Circle().strokeBorder(ShellPalette.accent.opacity(0.44)) }
                .shadow(color: .black.opacity(0.36), radius: 5, y: 2)
                .contentShape(Circle())
        }
        .buttonStyle(FerrexPressableButtonStyle())
        .accessibilityLabel("Back to top")
        .accessibilityIdentifier("back-to-top")
        .padding(.vertical, 16)
        .padding(direction == .rightToLeft ? .leading : .trailing, rightInset)
        .opacity(shown ? 1 : 0)
        .allowsHitTesting(shown)
        .accessibilityHidden(!shown)
        .ferrexAnimation(.surface, value: shown)
        .task(id: depth) {
            switch depth {
            case .nearTop: shown = false
            case .between: break
            case .deep:
                guard !shown else { return }
                do { try await Task.sleep(for: .milliseconds(FerrexMotionKind.focus.milliseconds)) }
                catch { return }
                shown = true
            }
        }
    }
}
