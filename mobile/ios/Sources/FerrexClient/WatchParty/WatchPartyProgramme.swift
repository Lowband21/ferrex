import SwiftUI
import struct FerrexRemoteCoreFfi.PartyPage
import struct FerrexRemoteCoreFfi.PartyResult
import struct FerrexRemoteCoreFfi.PartySnapshot
import struct FerrexRemoteCoreFfi.PartyProgramme

/// Keep picker results on the requesting screen. Shared queue rows are
/// addressed by entry ID, even when two episodes use the same file.
struct WatchPartyProgramme: View {
    let party: WatchParty
    let room: PartySnapshot
    let programme: PartyProgramme
    @FocusState private var editing: Bool

    var body: some View {
        switch party.panel {
        case .people: EmptyView()
        case .queue: queue
        case .find: search
        case .results: results
        case .choice(let result): actions(result)
        }
    }

    @ViewBuilder private var queue: some View {
        Section {
            Button { party.panel = .find } label: { Label("Find a title", systemImage: "magnifyingglass") }
                .accessibilityIdentifier("party-find")
            Button { party.find(.channels) } label: { Label("Channels", systemImage: "tv") }
                .accessibilityIdentifier("party-channels")
        }
        Section {
            if programme.queue.isEmpty {
                Text("The queue is empty. Anyone can add a title. The host chooses when to start.")
                    .foregroundStyle(.secondary)
            }
            ForEach(Array(programme.queue.enumerated()), id: \.element.id) { index, item in
                let title = item.title ?? "Unavailable title"
                Button {
                    party.panel = .choice(PartyResult(choice: .queued(entry: item.id), title: title))
                } label: {
                    HStack {
                        Text("\(index + 1)").monospacedDigit().foregroundStyle(.secondary)
                        if item.channel { Image(systemName: "tv").accessibilityLabel("Channel") }
                        Text(title).foregroundStyle(.primary)
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .accessibilityIdentifier("party-entry-\(index)")
            }
        } header: {
            Text("Up next")
        } footer: {
            if !programme.queue.isEmpty {
                Text(room.code == nil ? "Everyone can add titles. The host manages the order."
                                      : "Tap a title to play, move or remove it. The queue advances when playback finishes.")
            }
        }
    }

    private var term: String { party.query.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func submitSearch() {
        guard !term.isEmpty else { return }
        editing = false
        party.find(.titles(query: term))
    }

    private var search: some View {
        Section("Find a movie, series or episode") {
            TextField("Title", text: Binding(get: { party.query }, set: { value in
                if value.utf8.count <= 1024 && value.unicodeScalars.count <= 256 { party.query = value }
            }))
            .focused($editing)
            .submitLabel(.search)
            .onSubmit(submitSearch)
            .onAppear { editing = true }
            Button("Search", action: submitSearch).disabled(term.isEmpty)
        }
    }

    private func heading(_ page: PartyPage) -> String {
        switch page.catalog {
        case .playlist: "Group playlist"
        case .channels: "Your channels"
        case .episodes: "Choose an episode"
        case .titles(let query): "Results for “\(query)”"
        }
    }

    @ViewBuilder private var results: some View {
        if party.state.searching {
            Section { ProgressView("Finding titles…") }
        } else if let page = party.state.page {
            Section(heading(page)) {
                if page.results.isEmpty {
                    if case .playlist = page.catalog {
                        Text("No tracks are available on this page.").foregroundStyle(.secondary)
                    } else {
                        Text(page.catalog == .channels ? "No saved channels are available." : "No playable titles found.")
                            .foregroundStyle(.secondary)
                    }
                }
                ForEach(Array(page.results.enumerated()), id: \.offset) { _, result in
                    Button {
                        if case .playlist = page.catalog { party.requestTrack(result, from: page) }
                        else if case .series(let id) = result.choice { party.find(.episodes(series: id)) }
                        else { party.panel = .choice(result) }
                    } label: {
                        if case .queued(let entry) = result.choice, entry == programme.live?.playlist?.entry {
                            Label(result.title + " · Now playing", systemImage: "speaker.wave.2")
                        } else if case .series = result.choice {
                            Label("\(result.title) · Episodes", systemImage: "rectangle.stack")
                        } else {
                            Label(result.title, systemImage: page.catalog == .channels ? "tv" : "play.rectangle")
                        }
                    }
                    .disabled(programme.live?.playlist != nil && (!party.canControl || !party.directsPlaylist ||
                        result.choice == .queued(entry: programme.live?.playlist?.entry ?? "")))
                }
                if page.offset > 0 {
                    Button("Previous page") { party.find(page.catalog, offset: page.offset > 12 ? page.offset - 12 : 0) }
                }
                if page.more {
                    Button("Next page") { party.find(page.catalog, offset: page.offset + 12) }
                }
            }
        } else {
            Section { Button("Return to queue") { party.panel = .queue } }
        }
    }

    @ViewBuilder private func actions(_ result: PartyResult) -> some View {
        Section {
            Text(result.title).font(.headline)
            if party.state.choosing {
                ProgressView("Checking access on every screen…")
            } else if case .queued(let id) = result.choice {
                if let index = programme.queue.firstIndex(where: { $0.id == id }) {
                    if programme.queue[index].channel { channelNote }
                    if room.code != nil {
                        play(result)
                        if index > 0 {
                            Button("Move up") { party.editEntry(id, revision: programme.queueRevision, .earlier) }
                        }
                        if index + 1 < programme.queue.count {
                            Button("Move down") { party.editEntry(id, revision: programme.queueRevision, .later) }
                        }
                        Button("Remove from queue", role: .destructive) {
                            party.editEntry(id, revision: programme.queueRevision, .remove)
                        }
                    } else { Text("The host controls playback order.") }
                } else { Text("This title is no longer in the queue.") }
            } else {
                if case .channel = result.choice { channelNote }
                if room.code != nil { play(result) }
                Button { party.choose(result.choice, play: false) } label: {
                    Label("Add to queue", systemImage: "text.badge.plus")
                }
                .accessibilityIdentifier("party-add")
            }
        }
    }

    private func play(_ result: PartyResult) -> some View {
        Button { party.choose(result.choice, play: true) } label: {
            Label("Play for everyone", systemImage: "play.fill")
        }
        .accessibilityIdentifier("party-play-now")
    }

    private var channelNote: some View {
        Text("The party uses its own copy of the channel lineup.")
            .font(.subheadline).foregroundStyle(.secondary)
    }
}
