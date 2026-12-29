import SwiftUI
import UIKit

/// What lies behind a page: the canvas and over it the picture, if there is one.
///
/// The picture always fills the whole screen, wherever this view stands in it. Grounds that
/// meet show one picture without an edge, and nothing that scrolls or opens over a page
/// moves it. A page that slides away takes its ground along.
public struct FerrexGround: View {
    private let pictured: Bool

    /// Pages that bring their own artwork leave the picture out.
    public init(pictured: Bool = true) {
        self.pictured = pictured
    }

    public var body: some View {
        ZStack {
            Color.ferrex(.canvas)
            if pictured, let picture = FerrexLook.current.picture {
                FerrexGroundPicture(picture: picture)
            }
        }
        .ignoresSafeArea()
        .accessibilityHidden(true)
    }
}

private struct FerrexGroundPicture: UIViewRepresentable {
    let picture: FerrexDecodedImage

    func makeUIView(context: Context) -> FerrexGroundView { FerrexGroundView() }

    func updateUIView(_ view: FerrexGroundView, context: Context) {
        view.image.image = UIImage(cgImage: picture.cgImage)
    }
}

/// Shows its part of a picture that fills the root view of the window.
private final class FerrexGroundView: UIView {
    let image = UIImageView()

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        clipsToBounds = true
        image.contentMode = .scaleAspectFill
        image.clipsToBounds = true
        addSubview(image)
    }

    required init?(coder: NSCoder) { nil }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        setNeedsLayout()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        // A sheet stands over the root view, not in it, and keeps the plain canvas.
        guard let root = window?.rootViewController?.view, isDescendant(of: root) else {
            image.isHidden = true
            return
        }
        image.isHidden = false
        image.frame = CGRect(origin: CGPoint(x: 0, y: -convert(CGPoint.zero, to: root).y), size: root.bounds.size)
    }
}
