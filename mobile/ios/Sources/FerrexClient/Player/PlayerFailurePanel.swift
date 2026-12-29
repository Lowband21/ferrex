import SwiftUI
import FerrexDesign

/// Why playback stopped, with Retry when it can help and Close.
struct PlayerFailurePanel: View {
    let failure: PlayerFailure
    let title: String
    let canRetry: Bool
    let retry: () -> Void
    let close: () -> Void

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: "exclamationmark.triangle")
                .font(.largeTitle)
                .accessibilityHidden(true)
            if !title.isEmpty {
                Text(title).font(.headline).multilineTextAlignment(.center)
            }
            Text(failure.message)
                .font(.body)
                .multilineTextAlignment(.center)
                .foregroundStyle(.white.opacity(0.85))
            HStack(spacing: 16) {
                if canRetry {
                    Button("Retry", action: retry)
                        .buttonStyle(.ferrexFilled)
                }
                Button("Close", action: close)
                    .buttonStyle(.bordered)
            }
        }
        .foregroundStyle(.white)
        .padding(32)
        .frame(maxWidth: 480)
    }
}

