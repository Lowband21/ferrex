import SwiftUI
import FerrexPresentationCore

/// The frame owns the path. The sheet owns this visit's response. Returning
/// from Details reopens the same path and reads it again.
struct MediaConnectionsButton: View {
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    let route: ShellRoute

    var body: some View {
        if let shell, let store, let features = store.features, let session = features.session,
           let origin = MediaConnections.Node.origin(route), ShellRoute(shell.view) == route, shell.view.playback == nil {
            let caller = shell.view.caller
            let frame = shell.view.top.id
            let presented = Binding<MediaConnections.Trail?>(
                get: {
                    guard shell.isCurrent(caller), features.session == session,
                          let trail = features.connectionTrails[frame], trail.origin == origin else { return nil }
                    return trail
                },
                set: { next in
                    guard next == nil, shell.isCurrent(caller), features.session == session else { return }
                    features.connectionTrails.remove(frame)
                })
            Button {
                guard shell.isCurrent(caller), features.session == session else { return }
                features.connectionTrails.set(frame, MediaConnections.Trail(origin: origin))
            } label: {
                ViewThatFits(in: .horizontal) {
                    Label("Connections", systemImage: "point.3.connected.trianglepath.dotted")
                        .fixedSize(horizontal: true, vertical: false)
                    Image(systemName: "point.3.connected.trianglepath.dotted")
                }
                .font(.callout.weight(.semibold))
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
            }
            .accessibilityLabel("Connections")
            .accessibilityHint("Explore shared credits, paths and suggestions")
            .accessibilityIdentifier("media-connections")
            .sheet(item: presented) { trail in
                if shell.isCurrent(caller), features.session == session {
                    ConnectionsSheet(trail: trail, features: features, session: session,
                                     shell: shell, caller: caller, images: store.images,
                                     close: { presented.wrappedValue = nil })
                }
            }
        }
    }
}

/// A new query rebuilds the page even when SwiftUI retains the same sheet.
struct ConnectionsSheet: View {
    let trail: MediaConnections.Trail
    let features: LiveFeatureData
    let session: FeatureSession
    let shell: PhoneShellModel
    let caller: CallerToken
    let images: any BrowseImageSource
    let close: () -> Void

    var body: some View {
        ConnectionsVisit(trail: trail, visit: trail.visit, features: features, session: session,
                         shell: shell, caller: caller, images: images, close: close)
            .id(trail.visit)
    }
}

private struct ConnectionsVisit: View {
    let trail: MediaConnections.Trail
    let visit: UUID
    let features: LiveFeatureData
    let session: FeatureSession
    let shell: PhoneShellModel
    let caller: CallerToken
    let images: any BrowseImageSource
    let close: () -> Void
    @State private var page: MediaConnections.Page?
    @State private var message: String?
    @State private var busy = true
    @State private var text = ""

    private var current: Bool {
        features.session == session && shell.isCurrent(caller) && trail.visit == visit
            && features.connectionTrails[shell.view.top.id] === trail
    }

    private func back() {
        if current && !trail.back() { close() }
    }

    var body: some View {
        NavigationStack {
            Group {
                if !current {
                    Color.clear
                } else if busy {
                    ProgressView("Checking your library…")
                } else if let page {
                    results(page)
                } else {
                    ContentUnavailableView {
                        Label("Connections unavailable", systemImage: "exclamationmark.triangle")
                    } description: {
                        Text(message ?? "Try again when connected.")
                    } actions: {
                        Button("Refresh") { if current { trail.read(trail.query) } }
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(ShellPalette.canvas.ignoresSafeArea())
            .foregroundStyle(ShellPalette.text)
            .navigationTitle("Connections")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(action: back) { Label("Back", systemImage: "chevron.left") }
                }
                ToolbarItem(placement: .topBarTrailing) { Button("Close", action: close) }
            }
            .accessibilityAction(.escape) { back() }
        }
        .preferredColorScheme(.dark)
        .tint(ShellPalette.accent)
        .task {
            guard current else { return }
            text = trail.query.text ?? ""
            do {
                let answer = try await features.connections(trail.query, in: session)
                guard current && !Task.isCancelled else { return }
                page = answer
            } catch {
                guard current && !Task.isCancelled else { return }
                message = "Check your connection and library access. This feature needs a server with Connections."
            }
            busy = false
        }
    }

    private func results(_ page: MediaConnections.Page) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text(page.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    if !page.detail.isEmpty { Text(page.detail).foregroundStyle(ShellPalette.muted) }
                    if let notice = page.notice { Text(notice).foregroundStyle(ShellPalette.accent) }
                    if let message { Text(message).foregroundStyle(ShellPalette.accent) }
                    if let hint = page.searchHint {
                        HStack {
                            TextField(hint, text: $text)
                                .textFieldStyle(.roundedBorder)
                                .autocorrectionDisabled()
                                .submitLabel(.search)
                                .onSubmit(search)
                            Button("Search", action: search)
                        }
                    }
                    actions(page.actions, context: page.title)
                    ForEach(page.groups.indices, id: \.self) { i in
                        section(page.groups[i])
                    }
                    let c = page.coverage
                    Text("Credits in your library   ·   \(c.moviesWithCredits)/\(c.movies) films   ·   \(c.seriesWithCredits)/\(c.series) series   ·   \(c.episodesWithCredits)/\(c.episodes) episodes   ·   \(c.episodesWithGuests) episodes with guest credits")
                        .font(.footnote).foregroundStyle(ShellPalette.muted)
                }
                .padding()
            }
            .scrollDismissesKeyboard(.interactively)
            .onAppear {
                if let selected = trail.selection {
                    reader.scrollTo(selected, anchor: .center)
                }
            }
        }
    }

    private func search() {
        if current && !busy { trail.read(trail.query.searching(text)) }
    }

    private func actions(_ choices: [MediaConnections.Action], context: String) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 140), alignment: .leading)], alignment: .leading) {
            ForEach(choices.indices, id: \.self) { i in
                let choice = choices[i]
                Button {
                    if current && !busy { trail.read(choice.request) }
                } label: {
                    Text(choice.label).multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                }
                .buttonStyle(.bordered)
                .accessibilityLabel("\(choice.label), \(context)")
            }
        }
    }

    private func section(_ group: MediaConnections.Group) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Divider().overlay(ShellPalette.line)
            Text(kindLabel(group.kind)).font(.caption.weight(.bold)).foregroundStyle(ShellPalette.accent)
            Text(group.title).font(.title3.bold()).accessibilityAddTraits(.isHeader)
            if !group.detail.isEmpty { Text(group.detail).foregroundStyle(ShellPalette.muted) }
            if !group.actions.isEmpty { actions(group.actions, context: group.title) }
            if let change = group.interest, session.fullAccess {
                let label = change.follow ? "Follow this reason" : "Unfollow"
                Button { follow(change) } label: {
                    Label(label, systemImage: change.follow ? "plus.circle" : "minus.circle").frame(minHeight: 44)
                }
                .accessibilityLabel("\(label), \(group.title)")
            }
            ForEach(group.items.indices, id: \.self) { i in
                let item = group.items[i]
                if let route = item.open?.route {
                    card(item).id(route)
                } else {
                    card(item)
                }
            }
        }
    }

    private func kindLabel(_ kind: String) -> String {
        switch kind {
        case "shared": "IN COMMON"
        case "credits": "CREDITS"
        case "path": "CREDIT PATH"
        case "interest": "FOLLOWING"
        case "choice": "CHOICES"
        default: "SUGGESTIONS"
        }
    }

    private func card(_ card: MediaConnections.Card) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                if let link = card.open, let poster = link.poster {
                    BrowseArtwork(key: poster, images: images, width: 66)
                        .frame(width: 66, height: poster.category == .episode ? 40 : 99)
                        .clipShape(RoundedRectangle(cornerRadius: 6))
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(card.title).font(.headline)
                    if !card.subtitle.isEmpty {
                        Text(card.subtitle).font(.subheadline).foregroundStyle(ShellPalette.muted)
                    }
                    ForEach(card.reasons.indices, id: \.self) { i in Text(card.reasons[i]).font(.callout) }
                    if let route = card.open?.route {
                        Button {
                            guard current && !busy, session.scope.permits(route.library.value) else { return }
                            trail.selection = route
                            if !shell.open(.detail(item: route.item), caller: caller, title: card.title) {
                                trail.selection = nil
                                message = "This title couldn’t be opened. Check access and try another result."
                            }
                        } label: {
                            Label("Details", systemImage: "chevron.right.circle").frame(minHeight: 44)
                        }
                        .accessibilityLabel("Details for \(card.title)")
                    }
                }
            }
            if !card.actions.isEmpty { actions(card.actions, context: card.title) }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ShellPalette.bar, in: RoundedRectangle(cornerRadius: 12))
    }

    private func follow(_ change: MediaConnections.Interest) {
        guard current, !busy else { return }
        busy = true
        Task {
            guard current else { return }
            do {
                try await features.connectionInterest(change, in: session)
                if current { trail.read(trail.query) }
            } catch {
                if current {
                    page = nil
                    message = "The change couldn’t be confirmed. Refresh to check which reasons you follow."
                    busy = false
                }
            }
        }
    }
}
