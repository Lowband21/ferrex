import SwiftUI
import FerrexPresentationCore

/// The same membership and explicit Follow action in the guide and on Detail.
/// No channel is created by opening a series or refreshing its membership.
struct SeriesFollowAction: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let item: ItemKey
    let series: UInt64
    var open: ((String) -> Void)? = nil
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    private enum Status {
        case checking, available, sending, unavailable, uncertain
        case enrolled(String)
    }

    @State private var status = Status.checking
    @State private var attempt = 0
    @State private var visit = UUID()

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            switch status {
            case .enrolled(let id):
                let current = visit
                if let open {
                    Label("In Following", systemImage: "checkmark.circle")
                    Button("Open channel") {
                        guard current == visit, features.session == session else { return }
                        open(id)
                    }
                } else if let shell {
                    let navigator = PhoneShellBrowseNavigator(shell: shell)
                    let caller = navigator.caller
                    Button("Open Following", systemImage: "checkmark.circle") {
                        guard current == visit, features.session == session, session.fullAccess,
                              case .enrolled(let channel) = status, channel == id else { return }
                        navigator.openChannel(id, guide: features.channelGuide, caller: caller, leaving: nil)
                    }
                    .frame(minHeight: 44)
                    .accessibilityHint("Opens the channel where you follow this series.")
                } else {
                    Label("In Following", systemImage: "checkmark.circle")
                }
            case .checking:
                if open != nil { ProgressView("Checking Following…") }
            case .sending:
                ProgressView("Following series…")
            case .uncertain:
                Text("Couldn’t confirm the change. Check Following before trying again.")
                Button("Check Following") { attempt &+= 1 }.frame(minHeight: 44)
            case .unavailable:
                if open != nil {
                    Text("Couldn’t check whether you follow this series.")
                    Button("Try again") { attempt &+= 1 }
                }
            case .available:
                Button("Follow series in Channels", action: follow)
            }
        }
        .font(.subheadline)
        .task(id: "\(series):\(attempt)") { await load() }
        .onDisappear { visit = UUID() }
    }

    private func load() async {
        visit = UUID()
        let current = visit
        status = .checking
        do {
            let id = try await features.followingChannel(for: series, in: session)
            guard session == features.session, !Task.isCancelled, current == visit else { return }
            status = id.map(Status.enrolled) ?? .available
        } catch {
            guard session == features.session, !Task.isCancelled, current == visit else { return }
            status = .unavailable
        }
    }

    private func follow() {
        guard case .available = status, session == features.session else { return }
        let current = visit
        status = .sending
        Task { @MainActor in
            do {
                let result = try await features.followSeries(item, tmdb: series, in: session)
                guard features.session == session, current == visit else { return }
                status = .enrolled(result.channel)
                open?(result.channel)
            } catch {
                guard features.session == session, current == visit else { return }
                status = .uncertain
            }
        }
    }
}

/// Resolve a single search result after it is opened, including its library.
/// The write also rechecks the series through the live reference endpoint.
struct FollowSeriesChoice: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let row: MediaSearchResult
    let open: (String) -> Void
    @State private var tmdb: UInt64?
    @State private var loading = true
    @State private var refresh = 0

    var body: some View {
        List {
            Section {
                Text(row.title).font(.title2.bold())
                if !row.subtitle.isEmpty { Text(row.subtitle) }
                Text("Following keeps new episodes together and uses your regular watch progress.")
                    .foregroundStyle(GuideInk.quiet)
            }
            if loading {
                ProgressView("Checking series…")
            } else if let tmdb {
                SeriesFollowAction(features: features, session: session, item: row.route.item, series: tmdb, open: open)
            } else {
                Text("This series couldn’t be identified. You can still add it to a personal channel.")
                Button("Refresh") { refresh &+= 1 }
            }
        }
        .navigationTitle("Follow a series")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: refresh) { await loadSeries() }
    }

    private func loadSeries() async {
        loading = true
        tmdb = nil
        defer { loading = false }
        guard let data = try? features.current(session), row.kind == .series,
              row.route.media == row.media, row.route.kind == .series else { return }
        let result = await LiveDetailRecords(data: data).record(for: row.route.item)
        guard features.session == session, !Task.isCancelled,
              case .loaded(.series(let record, _, _), _) = result,
              record.id == row.media.value, record.library == row.route.library.value,
              let series = record.tmdbID, series > 0 else { return }
        tmdb = UInt64(series)
    }
}
