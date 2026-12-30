import AVFoundation
import FerrexDesign
import FerrexFoundation
import SwiftUI
import UIKit

/// A moment once more. Its still picture stays behind it, so nothing goes black while it opens or once it is over.
struct CutReplay: View {
    let excerpt: any CutExcerpt
    let still: UIImage?
    let insets: CutLayout.Insets
    let back: @MainActor () -> Void

    var body: some View {
        ZStack {
            Color.black
            if let still { Image(uiImage: still).resizable().scaledToFit() }
            if let live = excerpt as? NativeExcerpt {
                ExcerptSurface(excerpt: live).opacity(excerpt.pictured ? 1 : 0)
            }
            Color.clear.contentShape(Rectangle())
                .onTapGesture { excerpt.toggle() }
                .accessibilityHidden(true)
            if excerpt.phase == .paused {
                Image(systemName: "play.fill").font(.system(size: 32, weight: .semibold))
                    .frame(width: 68, height: 68).background(.black.opacity(0.62), in: Circle())
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
        .overlay(alignment: .topLeading) {
            CutButton("Back", icon: "chevron.left", action: back)
                .keyboardShortcut(.cancelAction)
                .accessibilityLabel("End replay")
                .accessibilityIdentifier("cut-end-replay")
                .padding(.top, insets.top + 4)
                .padding(.leading, max(14, insets.leading + 6))
        }
        .overlay(alignment: .bottomLeading) {
            HStack(spacing: 12) {
                Label("Replay", systemImage: "arrow.counterclockwise").font(.footnote.weight(.semibold))
                if excerpt.phase == .opening {
                    ProgressView().controlSize(.small).tint(.white)
                } else {
                    ProgressView(value: Double(min(excerpt.elapsedMS, excerpt.lengthMS)), total: Double(max(1, excerpt.lengthMS)))
                        .tint(.white).frame(width: 84)
                }
            }
            .padding(.horizontal, 14).frame(minHeight: 36)
            .background(.black.opacity(0.7), in: Capsule())
            .allowsHitTesting(false)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(excerpt.phase == .opening ? "Opening replay"
                                : excerpt.phase == .paused ? "Resume replay" : "Pause replay")
            .accessibilityValue("\(excerpt.elapsedMS / 1_000) of \(excerpt.lengthMS / 1_000) seconds")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { excerpt.toggle() }
            .padding(.bottom, insets.bottom + 18)
            .padding(.leading, max(14, insets.leading + 6))
        }
        .foregroundStyle(.white)
    }
}

/// From a picture on the page to the whole screen, and back into it.
struct FromPicture: Transition {
    let slot: CGRect
    let aspect: Double
    let size: CGSize
    /// Without movement the picture changes place at once.
    let still: Bool

    func body(content: Content, phase: TransitionPhase) -> some View {
        let whole = CGRect(origin: .zero, size: size)
        let shown = CutLayout.fit(aspect, in: whole)
        let away = !phase.isIdentity && !still
        let move = away ? CutLayout.Move(shown, to: CutLayout.fit(aspect, in: slot)) : .init()
        // On the way only the picture itself, not the black around it.
        let window = away ? shown : whole
        content
            .mask(alignment: .topLeading) {
                Rectangle().frame(width: window.width, height: window.height).offset(x: window.minX, y: window.minY)
            }
            .scaleEffect(x: move.x, y: move.y, anchor: .topLeading)
            .offset(move.offset)
    }
}

private struct ExcerptSurface: UIViewRepresentable {
    let excerpt: NativeExcerpt

    func makeUIView(context: Context) -> ExcerptSurfaceView { ExcerptSurfaceView() }
    func updateUIView(_ view: ExcerptSurfaceView, context: Context) { view.show(excerpt) }
    static func dismantleUIView(_ view: ExcerptSurfaceView, coordinator: ()) { view.retire() }
}

final class ExcerptSurfaceView: UIView {
    private let playerLayer = AVPlayerLayer()
    private var readiness: NSKeyValueObservation?
    private weak var excerpt: NativeExcerpt?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
        layer.addSublayer(playerLayer)
    }

    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        playerLayer.frame = bounds
        CATransaction.commit()
    }

    func show(_ excerpt: NativeExcerpt) {
        self.excerpt = excerpt
        switch excerpt.engine {
        case .primary? where playerLayer.player !== excerpt.player:
            playerLayer.player = excerpt.player
            readiness = playerLayer.observe(\.isReadyForDisplay, options: [.initial, .new]) { [weak self] _, _ in
                Task { @MainActor [weak self] in
                    guard let self, self.playerLayer.isReadyForDisplay else { return }
                    self.excerpt?.primaryDisplayReady()
                }
            }
        case .local?:
            guard let surface = excerpt.surface, surface.superview !== self else { return }
            surface.frame = bounds
            surface.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            addSubview(surface)
        default: break
        }
    }

    func retire() {
        readiness?.invalidate()
        readiness = nil
        playerLayer.player = nil
        subviews.forEach { $0.removeFromSuperview() }
        excerpt = nil
    }
}

/// Moves the player's surface so that its picture fills `slot`, or leaves it where it is.
struct HeldPicture: ViewModifier {
    let slot: CGRect?
    /// Of the film itself, however it is made to fill the screen. Nil until it is known: then it has that of `slot`.
    let aspect: Double?
    let sizing: PlayerSizing

    func body(content: Content) -> some View {
        content.visualEffect { [slot, aspect, sizing] surface, proxy in
            let move = Self.move(slot, aspect: aspect, sizing: sizing, size: proxy.size)
            return surface.scaleEffect(x: move.x, y: move.y, anchor: .topLeading).offset(move.offset)
        }
    }

    nonisolated static func move(_ slot: CGRect?, aspect: Double?, sizing: PlayerSizing, size: CGSize) -> CutLayout.Move {
        guard let slot, slot.width > 0, slot.height > 0 else { return .init() }
        let aspect = aspect ?? Double(slot.width / slot.height)
        let screen = CGRect(origin: .zero, size: size)
        let picture = switch sizing {
        case .fit: CutLayout.fit(aspect, in: screen)
        case .zoom: CutLayout.fill(aspect, over: screen)
        case .stretch: screen
        }
        return .init(picture, to: CutLayout.fit(aspect, in: slot))
    }
}
