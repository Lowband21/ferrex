import SwiftUI
import FerrexDesign

/// An immediate replay keeps the picture in place. A miss should feel like
/// one recoverable transport action, with no detour into history or settings.
struct StoryExchangePanel: View {
    let story: StoryController
    let seek: (Double) -> Void

    var body: some View {
        ZStack {
            Color.black.opacity(0.44).ignoresSafeArea()
            ScrollView {
                VStack(spacing: 14) {
                    Label("Replay exchange", systemImage: "captions.bubble.fill")
                        .font(.headline)
                        .accessibilityAddTraits(.isHeader)
                    if story.busy {
                        ProgressView("Finding the last exchange…").tint(.white)
                    } else if let notice = story.notice {
                        Text(verbatim: notice)
                            .font(.callout)
                            .fixedSize(horizontal: false, vertical: true)
                            .accessibilityIdentifier("exchange-feedback")
                            .onAppear { AccessibilityNotification.Announcement(notice).post() }
                        Button {
                            if let target = story.rewindInstead() { seek(target) }
                        } label: {
                            Label("Back 15 seconds", systemImage: "gobackward.15")
                                .frame(minHeight: 32)
                        }
                        .buttonStyle(.ferrexFilled)
                        .accessibilityIdentifier("exchange-rewind")
                        if story.exchangeRetry {
                            Button("Try again") { story.prepareExchange() }
                                .frame(minHeight: 44)
                        }
                    }
                    Button(story.busy ? "Cancel" : "Return to video", role: .cancel) { story.leave() }
                        .frame(minHeight: 44)
                        .keyboardShortcut(.cancelAction)
                        .accessibilityIdentifier("exchange-cancel")
                }
                .multilineTextAlignment(.center)
                .foregroundStyle(.white)
                .padding(.horizontal, 24)
                .padding(.vertical, 16)
                .frame(maxWidth: 364)
                .background(.black.opacity(0.88), in: RoundedRectangle(cornerRadius: 22))
                .frame(maxWidth: .infinity)
                .padding(.horizontal)
            }
            .defaultScrollAnchor(.center)
            .scrollBounceBehavior(.basedOnSize)
        }
        .privacySensitive()
        .accessibilityAction(.escape) { story.leave() }
    }
}
