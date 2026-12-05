import SwiftUI

/// The 2 pt progress strip under or across artwork (Android
/// `MobileMediaProgressBar`): an untokened track with an accent fill.
public struct FerrexProgressStrip: View {
    private let fraction: Double
    private let label: String?

    /// `label` makes the strip its own VoiceOver element ("Dune progress");
    /// leave it nil inside a card that already speaks its progress.
    public init(fraction: Double, label: String? = nil) {
        self.fraction = fraction.isFinite ? min(max(fraction, 0), 1) : 0
        self.label = label
    }

    public var body: some View {
        Rectangle()
            .fill(.ferrex(.progressTrack))
            .frame(height: FerrexMetrics.progressStrip)
            .overlay(alignment: .leading) {
                GeometryReader { proxy in
                    Rectangle()
                        .fill(.ferrex(.accent))
                        .frame(width: proxy.size.width * fraction)
                }
            }
            .accessibilityElement()
            .accessibilityLabel(label ?? "")
            .accessibilityValue(Text(fraction, format: .percent.precision(.fractionLength(0))))
            .accessibilityHidden(label == nil)
    }
}

/// A watch-state marker for rows and detail headers: a filled check when
/// watched, a half circle in progress, nothing when unwatched.
public struct FerrexWatchIndicator: View {
    private let state: FerrexWatchState

    public init(_ state: FerrexWatchState) {
        self.state = state
    }

    public var body: some View {
        switch state {
        case .watched:
            Image(ferrexIcon: .watched)
                .foregroundStyle(.ferrex(.accent))
                .accessibilityLabel(state.label)
        case .inProgress:
            Image(ferrexIcon: .inProgress)
                .foregroundStyle(.ferrex(.accent))
                .accessibilityLabel(state.label)
        case .unwatched:
            EmptyView()
        }
    }
}

/// A count on a control (active filters): accent capsule, canvas digits.
/// Decorative; the control's own label must say the count.
public struct FerrexCountBadge: View {
    private let count: Int

    public init(_ count: Int) {
        self.count = count
    }

    public var body: some View {
        Text(count > 99 ? "99+" : "\(count)")
            .ferrexFont(.labelSmall)
            .foregroundStyle(.ferrex(.canvas))
            .padding(.horizontal, FerrexSpace.xs)
            .frame(minWidth: 18, minHeight: 18)
            .background(Capsule().fill(.ferrex(.accent)))
            .accessibilityHidden(true)
    }
}
