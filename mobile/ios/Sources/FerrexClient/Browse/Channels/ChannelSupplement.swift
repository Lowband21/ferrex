import SwiftUI
import FerrexConnectFfi

enum GuideSupplement: String, Identifiable {
    case activity = "Recent activity"
    case episodes = "Included episodes"
    var id: Self { self }
}

/// An occurrence may point to the same title as the previous occurrence.
/// Only event IDs identify history rows. Reject a looping cursor without
/// replacing the last readable page.
struct GuidePages<Row> {
    private(set) var rows: [Row] = []
    private(set) var cursor: String?
    private(set) var loaded = false
    private var seen = Set<String>()
    private var cursors = Set<String>()

    mutating func append(_ page: [Row], id: KeyPath<Row, String>, next: String?) throws {
        let ids = Set(page.map { $0[keyPath: id] })
        guard (!loaded || cursor != nil), ids.count == page.count, seen.isDisjoint(with: ids),
              next.map({ !cursors.contains($0) }) ?? true else { throw ChannelDeliveryError.changed }
        if let next { cursors.insert(next) }
        rows.append(contentsOf: page)
        seen.formUnion(ids)
        cursor = next
        loaded = true
    }
}

struct ChannelSupplement: View {
    let kind: GuideSupplement
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let card: ChannelCard
    @Environment(\.dismiss) private var dismiss
    @State private var events = GuidePages<ChannelEvent>()
    @State private var choices = GuidePages<ChannelSeriesChoice>()
    @State private var loading = true
    @State private var failed = false
    @State private var attempt = 0

    var body: some View {
        NavigationStack {
            List {
                if features.session == directory.session {
                    switch kind {
                    case .activity: activity
                    case .episodes: episodes
                    }
                    if loading {
                        ProgressView("Loading…")
                    } else if failed {
                        Text("This page couldn’t be checked. Refresh the channel if its schedule has changed.")
                        Button("Try again") { reload() }
                    } else if events.cursor != nil || choices.cursor != nil {
                        Button("Show more") { reload() }
                    }
                }
            }
            .listBackToTop()
            .scrollContentBackground(.hidden).background(ShellPalette.canvas)
            .navigationTitle(kind.rawValue).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .task(id: attempt) { await read() }
        }
        .tint(GuideInk.accent)
        .preferredColorScheme(.dark)
    }

    private var activity: some View {
        Section(card.title) {
            if events.loaded && events.rows.isEmpty && events.cursor == nil {
                Text("Titles you play or skip on this channel will appear here.")
            }
            ForEach(events.rows, id: \.id) { event in
                VStack(alignment: .leading, spacing: 6) {
                    Text(event.title ?? "Unavailable title").font(.headline)
                    Text(event.skipped ? "Skipped" : "Played")
                        .font(.subheadline.weight(.semibold)).foregroundStyle(GuideInk.accent)
                    Text(Date(timeIntervalSince1970: Double(event.recordedMs) / 1000),
                         format: .dateTime.month().day().year().hour().minute())
                        .font(.footnote).foregroundStyle(GuideInk.quiet)
                }
                .accessibilityElement(children: .combine).padding(.vertical, 4)
            }
        }
    }

    private var episodes: some View {
        Section {
            if choices.loaded && choices.rows.isEmpty && choices.cursor == nil {
                Text("No series with independent watch history yet.")
            }
            ForEach(choices.rows, id: \.key) { choice in EpisodeSummary(choice: choice) }
        } header: {
            Text(card.title)
        } footer: {
            Text("To choose episodes, edit sources and review the lineup. The same choices apply wherever this series uses independent watch history.")
        }
    }

    private func reload() {
        loading = true
        failed = false
        attempt &+= 1
    }

    private func read() async {
        do {
            switch kind {
            case .activity:
                let page = try await features.channelHistory(card, from: directory, cursor: events.cursor)
                guard !Task.isCancelled, features.session == directory.session else { return }
                try events.append(page.events, id: \.id, next: page.cursor)
            case .episodes:
                let page = try await features.channelChoices(card, from: directory, cursor: choices.cursor)
                guard !Task.isCancelled, features.session == directory.session else { return }
                try choices.append(page.series, id: \.key, next: page.cursor)
            }
        } catch {
            guard !Task.isCancelled else { return }
            failed = true
        }
        loading = false
    }
}
