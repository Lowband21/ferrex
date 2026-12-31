import SwiftUI
import FerrexConnectFfi
import FerrexDesign

/// Why playback stopped, with Retry when it can help, another source that has the title, and Close.
struct PlayerFailurePanel: View {
    let failure: PlayerFailure
    let title: String
    let canRetry: Bool
    var offer: FilmSource? = nil
    let retry: () -> Void
    var playOffer: () -> Void = {}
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
            // A name can be long.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { actions }
                VStack(spacing: 16) { actions }
            }
        }
        .foregroundStyle(.white)
        .padding(32)
        .frame(maxWidth: 480)
    }

    @ViewBuilder
    private var actions: some View {
        if let offer {
            Button(action: playOffer) {
                Text(verbatim: offer.invitation).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
            }
            .buttonStyle(.ferrexFilled)
            .accessibilityIdentifier("player-offer")
        }
        if canRetry {
            let again = Button("Retry", action: retry)
            // One of them leads. What the server proposes is more likely to play than another try.
            if offer == nil { again.buttonStyle(.ferrexFilled) } else { again.buttonStyle(.bordered) }
        }
        Button("Close", action: close)
            .buttonStyle(.bordered)
    }
}

