import SwiftUI
import UIKit
import FerrexDesign

struct PlayerTimeline: View {
    let controller: PlayerController
    @Binding var scrubbing: Bool
    let interacted: () -> Void
    @State private var preview: Double?

    var body: some View {
        let position = controller.position
        let duration = position?.duration.flatMap { $0.isFinite && $0 > 0 ? $0 : nil } ?? 0
        let shown = preview ?? position?.seconds ?? 0
        let generation = controller.playbackGeneration
        HStack(spacing: 12) {
            Text(PlayerClock.label(shown)).accessibilityHidden(true)
            PlayerSeekBar(seconds: shown, duration: duration) { value in
                preview = value
                if scrubbing != (value != nil) { scrubbing = value != nil }
            } seek: { seconds in
                guard generation == controller.playbackGeneration else { return }
                interacted()
                controller.seek(to: seconds)
            }
            .tint(.ferrex(.progress))
            .frame(minWidth: 80, maxWidth: .infinity, minHeight: 44, maxHeight: 44)
            Text(duration == 0 ? "–:––" : "−" + PlayerClock.label(max(0, duration - shown)))
                .accessibilityHidden(true)
        }
        .font(.caption.weight(.medium).monospacedDigit())
        .lineLimit(1)
        .minimumScaleFactor(0.7)
        .onDisappear { scrubbing = false }
    }
}

private struct PlayerSeekBar: UIViewRepresentable {
    let seconds: Double
    let duration: Double
    let preview: (Double?) -> Void
    let seek: (Double) -> Void

    func makeUIView(context: Context) -> PlayerSlider { PlayerSlider() }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: PlayerSlider, context: Context) -> CGSize? {
        CGSize(width: proposal.width ?? 80, height: 44)
    }

    func updateUIView(_ slider: PlayerSlider, context: Context) {
        slider.preview = preview
        slider.seek = seek
        slider.follow(seconds: seconds, duration: duration)
    }
}

/// Keep both the thumb and the seek target independent of incoming decoder
/// ticks for the entire drag. A cancellation never commits a seek.
final class PlayerSlider: UISlider, UIGestureRecognizerDelegate {
    var preview: ((Double?) -> Void)?
    var seek: ((Double) -> Void)?
    private var dragging = false

    override init(frame: CGRect) {
        super.init(frame: frame)
        accessibilityIdentifier = "player-position"
        accessibilityLabel = "Position"
        setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        addTarget(self, action: #selector(beginDrag), for: .touchDown)
        addTarget(self, action: #selector(changed), for: .valueChanged)
        addTarget(self, action: #selector(finish), for: [.touchUpInside, .touchUpOutside])
        addTarget(self, action: #selector(cancel), for: .touchCancel)
        let tap = UITapGestureRecognizer(target: self, action: #selector(jump(_:)))
        tap.delegate = self
        addGestureRecognizer(tap)
    }

    required init?(coder: NSCoder) { nil }

    func follow(seconds: Double, duration: Double) {
        guard !dragging else { return }
        isEnabled = duration > 0
        maximumValue = Float(max(duration, 1))
        value = Float(min(max(0, seconds), duration))
        updateLabel()
    }

    private func updateLabel() {
        accessibilityValue = isEnabled ? "\(PlayerClock.label(Double(value))) of \(PlayerClock.label(Double(maximumValue)))" : nil
    }

    @objc private func beginDrag() {
        dragging = true
        preview?(Double(value))
    }

    @objc private func changed() {
        updateLabel()
        if dragging { preview?(Double(value)) } else { seek?(Double(value)) }
    }

    @objc private func finish() {
        guard dragging else { return }
        dragging = false
        preview?(nil)
        seek?(Double(value))
    }

    @objc private func cancel() {
        dragging = false
        preview?(nil)
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        let thumb = thumbRect(forBounds: bounds, trackRect: trackRect(forBounds: bounds), value: value)
        return isEnabled && !thumb.insetBy(dx: -8, dy: -12).contains(touch.location(in: self))
    }

    @objc private func jump(_ tap: UITapGestureRecognizer) {
        guard isEnabled, !dragging else { return }
        let track = trackRect(forBounds: bounds)
        let start = thumbRect(forBounds: bounds, trackRect: track, value: minimumValue).midX
        let end = thumbRect(forBounds: bounds, trackRect: track, value: maximumValue).midX
        guard start != end else { return }
        let fraction = min(1, max(0, (tap.location(in: self).x - start) / (end - start)))
        value = maximumValue * Float(fraction)
        changed()
    }

    override func accessibilityIncrement() { adjust(10) }
    override func accessibilityDecrement() { adjust(-10) }

    private func adjust(_ step: Float) {
        guard isEnabled else { return }
        value = min(maximumValue, max(0, value + step))
        changed()
    }
}
