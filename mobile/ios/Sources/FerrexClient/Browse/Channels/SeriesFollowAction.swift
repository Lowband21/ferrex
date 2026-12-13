import SwiftUI
import FerrexPresentationCore

/// Reading Detail never changes Following or claims channel playback.
struct SeriesFollowAction: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let item: ItemKey
    let series: UInt64

    @State private var membership: Bool?
    @State private var checking = true
    @State private var uncertain = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if membership == true {
                Label("In Following", systemImage: "checkmark.circle")
            } else if uncertain {
                Text("Couldn’t confirm the change. Check Following in Channels.")
            } else if membership == false {
                Button("Follow series in Channels") {
                    guard !checking, session == features.session else { return }
                    checking = true
                    Task { @MainActor in
                        do {
                            _ = try await features.followSeries(item, tmdb: series, in: session)
                            guard features.session == session else { return }
                            membership = true
                        } catch {
                            guard features.session == session else { return }
                            membership = nil
                            uncertain = true
                        }
                    }
                }
                .disabled(checking)
            }
        }
        .font(.subheadline)
        .task(id: series) {
            membership = nil
            checking = true
            uncertain = false
            let current = try? await features.followsSeries(series, in: session)
            guard session == features.session, !Task.isCancelled else { return }
            membership = current
            checking = false
        }
    }
}
