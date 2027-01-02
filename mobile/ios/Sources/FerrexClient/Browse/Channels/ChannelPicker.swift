import SwiftUI
import FerrexDesign
import FerrexConnectFfi
import FerrexFoundation
import FerrexPresentationCore
import FerrexPresentationFfi

/// Uses the app's ordinary, grant-checked search. Each page replaces the
/// results for its exact query. An episode never becomes a rotating source.
struct ChannelPicker: View {
    enum Purpose {
        case edit(ChannelEditorModel)
        case follow((String) -> Void)
        case artwork(ChannelCoverSlot, (BrowseImageKey) -> Void)
    }

    let purpose: Purpose
    let features: LiveFeatureData
    let session: FeatureSession
    @Environment(\.dismiss) private var dismiss
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @State private var tab: MediaSearchTab = .movies
    @State private var text = ""
    @State private var rows = [MediaSearchResult]()
    @State private var cursor: String?
    @State private var loading = false
    @State private var problem: String?
    @State private var version = 0

    private var query: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var allTitles: Bool {
        switch purpose {
        case .edit(let model): model.kind == .manual
        case .follow: false
        case .artwork: true
        }
    }
    private var heading: String {
        switch purpose {
        case .edit: allTitles ? "Add titles" : "Add series"
        case .follow: "Follow a series"
        case .artwork: "Choose from library"
        }
    }
    private var explanation: String {
        switch purpose {
        case .edit: allTitles ? "Add a series for unwatched episodes, or open it to choose individual episodes."
                              : "Each series gets a turn in your schedule."
        case .follow: "Search for a series to add to Following."
        case .artwork: "Search by title for a poster, backdrop or episode still. Choosing artwork leaves your lineup unchanged."
        }
    }
    private var searchTab: MediaSearchTab { allTitles ? tab : .series }
    private var input: MediaSearchRequest { MediaSearchRequest(text: query, tab: searchTab, cursor: cursor) }

    var body: some View {
        FerrexList {
            if allTitles {
                Picker("Search in", selection: $tab) {
                    Text("Movies").tag(MediaSearchTab.movies)
                    Text("Series & episodes").tag(MediaSearchTab.series)
                }.modifier(ChannelChoiceStyle())
            }
            if query.isEmpty {
                ContentUnavailableView(allTitles ? "Find titles" : "Find a series",
                                       systemImage: "magnifyingglass", description: Text(explanation))
            } else {
                if rows.isEmpty && !loading && problem == nil {
                    Text("No results. Try another title.").foregroundStyle(GuideInk.quiet)
                }
                ForEach(rows, id: \.route) { row in resultRow(row) }
                if cursor != nil && !loading && problem == nil {
                    Button("More results") { version &+= 1 }
                }
            }
        }
        .listBackToTop()
        .ferrexPageTitle(heading)
        .searchable(text: $text, placement: .navigationBarDrawer(displayMode: .always), prompt: "Search by title")
        .toolbar {
            if case .edit(let model) = purpose, model.kind == .manual {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done (\(model.items.count))") { dismiss() }
                }
            }
        }
        .onChange(of: tab) { _, _ in restart() }
        .onChange(of: text) { _, _ in restart() }
        .overlay { if loading { ProgressView("Searching…").padding().background(.regularMaterial) } }
        .ferrexFeedback(problem.map { message in
            FerrexFeedback("Search", message, kind: .warningToast,
                           action: FerrexStatusAction("Try again") { version &+= 1 })
        })
        .task(id: version) { await search() }
        .onServerReturn { if problem != nil { version &+= 1 } }
    }

    @ViewBuilder private func resultRow(_ row: MediaSearchResult) -> some View {
        switch purpose {
        case .edit(let model):
            searchRow(row, model: model)
        case .follow(let open):
            NavigationLink {
                FollowSeriesChoice(features: features, session: session, row: row, open: open)
            } label: { resultLabel(row) }
        case .artwork(let slot, let choose):
            NavigationLink {
                ChannelLibraryArtwork(features: features, session: session, row: row, slot: slot, choose: choose)
            } label: { resultLabel(row) }
        }
    }

    private func resultLabel(_ row: MediaSearchResult) -> some View {
        HStack(spacing: 14) {
            if let images = store?.images {
                BrowseArtwork(key: row.poster, images: images, symbol: row.kind == .movie ? "film" : "tv", width: 46)
                    .frame(width: 46, height: 66).clipShape(RoundedRectangle(cornerRadius: 5))
            }
            VStack(alignment: .leading, spacing: 5) {
                Text(row.title).font(.headline)
                if !row.subtitle.isEmpty { Text(row.subtitle).font(.subheadline).foregroundStyle(GuideInk.quiet) }
            }
        }
    }

    @ViewBuilder private func searchRow(_ row: MediaSearchResult, model: ChannelEditorModel) -> some View {
        let selected = model.personal
            ? model.sources.contains { $0.kind == .series && $0.target == row.media.value }
            : model.items.contains { $0.route == row.route }
        HStack(spacing: 14) {
            if let images = store?.images {
                BrowseArtwork(key: row.poster, images: images, symbol: row.kind == .movie ? "film" : "tv", width: 46)
                    .frame(width: 46, height: 66).clipShape(RoundedRectangle(cornerRadius: 5))
            }
            VStack(alignment: .leading, spacing: 5) {
                Text(row.title).font(.headline)
                if !row.subtitle.isEmpty { Text(row.subtitle).font(.subheadline).foregroundStyle(GuideInk.quiet) }
                if model.kind == .manual && row.kind == .series {
                    NavigationLink("Choose episodes") {
                        EpisodePicker(model: model, row: row, features: features, session: session)
                    }.font(.subheadline)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
            Button {
                if model.personal {
                    model.addSource(series: true, id: row.media.value, title: row.title)
                    dismiss()
                } else {
                    model.toggle(row.route, title: row.title)
                }
            } label: {
                if selected && model.personal {
                    Text("Add again").font(.subheadline)
                } else {
                    Image(systemName: selected ? "checkmark.circle.fill" : "plus.circle")
                        .font(.title2).frame(width: 44, height: 44)
                }
            }
            .buttonStyle(.borderless)
            .disabled(!selected && model.kind == .manual && model.items.count >= 50)
            .accessibilityLabel("\(selected && model.kind == .manual ? "Remove" : "Add") \(row.title)")
        }
    }

    private func restart() {
        rows = []
        problem = nil
        cursor = nil
        version &+= 1
    }

    private func search() async {
        let request = input
        let token = version
        guard !request.text.isEmpty, let data = try? features.current(session) else { loading = false; return }
        loading = true
        problem = nil
        defer { if version == token { loading = false } }
        if cursor == nil {
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
        }
        let result = await LiveSearch(data: data).search(request)
        guard !Task.isCancelled, token == version, input == request, features.session == session else { return }
        if let failure = result.failure { problem = failure.message; return }
        guard let page = result.page else { cursor = nil; return }
        var seen = Set(rows.map(\.route))
        for case .resolved(let row) in page.rows {
            guard row.kind == .series || allTitles && (row.kind == .movie || row.kind == .episode),
                  seen.insert(row.route).inserted else { continue }
            rows.append(row)
        }
        cursor = page.nextCursor != request.cursor ? page.nextCursor : nil
    }
}

private struct EpisodePicker: View {
    let model: ChannelEditorModel
    let row: MediaSearchResult
    let features: LiveFeatureData
    let session: FeatureSession
    @State private var episodes = [DetailEpisode]()
    @State private var loaded = false
    @State private var attempt = 0
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        FerrexList {
            if !loaded { ProgressView("Checking episodes…") }
            else if episodes.isEmpty {
                Text("No available episodes.")
                Button("Refresh") { attempt &+= 1 }
            }
            ForEach(seasons, id: \.self) { season in
                seasonSection(season)
            }
        }
        .listBackToTop()
        .ferrexPageTitle(row.title)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Done (\(model.items.count))") { dismiss() }
            }
        }
        .task(id: attempt) { await loadEpisodes() }
    }

    private var seasons: [UInt32] {
        Set(episodes.map(\.seasonNumber)).sorted()
    }

    private func seasonSection(_ number: UInt32) -> some View {
        let title = number == 0 ? "Specials" : "Season \(number)"
        let entries = episodes.filter { $0.seasonNumber == number }
        return Section(title) {
            ForEach(entries, id: \.id) { episode in
                if let id = BrowseID(episode.id) {
                    episodeButton(episode, id: id)
                }
            }
        }
    }

    private func episodeButton(_ episode: DetailEpisode, id: BrowseID) -> some View {
        let route = BrowseDetailRoute(kind: .episode, media: id, series: row.media, library: row.route.library)
        let selected = model.items.contains { $0.route == route }
        let title = "\(row.title) · S\(episode.seasonNumber) E\(episode.episodeNumber) · \(episode.title)"
        return Button {
            model.toggle(route, title: title)
        } label: {
            HStack {
                Text("\(episode.episodeNumber) · \(episode.title)").foregroundStyle(ShellPalette.text)
                Spacer()
                Image(systemName: selected ? "checkmark.circle.fill" : "plus.circle")
            }.frame(minHeight: 44)
        }
        .disabled(!selected && model.items.count >= 50)
        .accessibilityLabel(Text("\(selected ? "Remove" : "Add") \(title)"))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func loadEpisodes() async {
        loaded = false
        defer { loaded = true }
        guard let data = try? features.current(session) else { return }
        let result = await LiveDetailRecords(data: data).record(for: row.route.item)
        guard features.session == session, !Task.isCancelled,
              case .loaded(.series(_, _, .available(let items)), _) = result else { return }
        let series = row.media.value
        let library = row.route.library.value
        episodes = items.filter { item in
            item.series == series && (item.library == nil || item.library == library)
        }
    }
}
