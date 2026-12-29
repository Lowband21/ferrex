import SwiftUI
import FerrexDesign
import FerrexPresentationCore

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
    @State private var turned: MediaConnections.Place?
    @State private var appeared = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var type

    private var feedback: [FerrexFeedback] {
        guard current, !busy, let page else { return [] }
        var reports: [FerrexFeedback] = []
        if let message { reports.append(FerrexFeedback("Connections", message, onDismiss: { self.message = nil })) }
        if let notice = page.notice { reports.append(FerrexFeedback(notice, kind: .warningToast)) }
        return reports
    }

    private var movement: Animation? {
        reduceMotion ? nil : .easeInOut(duration: 0.22)
    }

    private var current: Bool {
        features.session == session && shell.isCurrent(caller) && trail.visit == visit
            && features.connectionTrails[shell.view.top.id] === trail
    }

    private func back() {
        guard current else { return }
        if turned != nil {
            withAnimation(movement) { turned = nil }
        } else if !trail.back() {
            close()
        }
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
                        .opacity(appeared || reduceMotion ? 1 : 0.65)
                        .offset(x: appeared || reduceMotion ? 0 : (trail.returning ? -28 : 28))
                        .onAppear { withAnimation(movement) { appeared = true } }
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
            .background {
                ConnectionBackdrop(scene: current && !busy && page != nil ? (trail.backdrop ?? trail.cover) : nil,
                                   images: images)
            }
            .foregroundStyle(ShellPalette.text)
            .ferrexFeedback(feedback)
            .navigationTitle("Connections")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button(action: back) { Label("Back", systemImage: "chevron.left") }
                }
                ToolbarItem(placement: .topBarTrailing) { Button("Close", action: close) }
            }
            .accessibilityAction(.escape) { back() }
            .interactiveDismissDisabled(turned != nil)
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
            PageScrollView(reader) {
                VStack(alignment: .leading, spacing: 24) {
                    origin(page)
                    ForEach(page.groups.indices, id: \.self) { i in
                        section(page, index: i)
                            .padding(.horizontal, 16)
                    }
                    coverage(page.coverage).padding(.horizontal, 16)
                }
                .padding(.bottom, 32)
            }
            .scrollDismissesKeyboard(.interactively)
            .onAppear {
                if let place = trail.place {
                    reader.scrollTo(place, anchor: .center)
                }
            }
            .onChange(of: turned) { old, next in
                withAnimation(movement) {
                    if let next {
                        reader.scrollTo(Expansion(place: next), anchor: .bottom)
                    } else if let old {
                        reader.scrollTo(old, anchor: .center)
                    }
                }
            }
        }
    }

    private struct Expansion: Hashable {
        let place: MediaConnections.Place
    }

    private func origin(_ page: MediaConnections.Page) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 14) {
                if let cover = trail.cover, !type.isAccessibilitySize {
                    let landscape = cover.category != .poster
                    let width: CGFloat = landscape ? 88 : 54
                    BrowseArtwork(key: cover, images: images, width: width)
                        .frame(width: width, height: landscape ? 50 : 81)
                        .clipShape(RoundedRectangle(cornerRadius: 6))
                        .rotation3DEffect(.degrees(appeared || reduceMotion ? 0 : (trail.returning ? 36 : -36)),
                                          axis: (x: 0, y: 1, z: 0))
                }
                VStack(alignment: .leading, spacing: 5) {
                    if page.detail == ConnectionCopy.related {
                        Text("What to watch after").font(.subheadline.weight(.medium)).foregroundStyle(ShellPalette.accent)
                    }
                    Text(page.title)
                        .font(type.isAccessibilitySize ? .title2.bold() : .largeTitle.bold())
                        .accessibilityAddTraits(.isHeader)
                    if !page.detail.isEmpty && page.detail != ConnectionCopy.related {
                        Text(page.detail).font(.subheadline).foregroundStyle(ShellPalette.muted)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            if let person = page.profile {
                ConnectionAbout(name: page.title, profile: person, features: features, session: session,
                                current: { current })
                    .id(person.id)
            }
            if let hint = page.searchHint {
                ViewThatFits(in: .horizontal) {
                    HStack { field(hint); searchButton.fixedSize() }
                    VStack(alignment: .leading) { field(hint); searchButton }
                }
            }
            actions(page.actions, context: page.title)
        }
        .padding(.horizontal, 16)
        .padding(.top, 16)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func field(_ hint: String) -> some View {
        TextField(hint, text: $text)
            .textFieldStyle(.roundedBorder)
            .autocorrectionDisabled()
            .submitLabel(.search)
            .onSubmit(search)
    }

    private var searchButton: some View {
        Button("Search", action: search).frame(minHeight: 44)
    }

    private func search() {
        if current && !busy { trail.read(trail.query.searching(text)) }
    }

    @ViewBuilder
    private func actions(_ choices: [MediaConnections.Action], context: String,
                         from place: MediaConnections.Place? = nil, card: MediaConnections.Card? = nil) -> some View {
        if !choices.isEmpty {
            ConnectionActions(choices: choices, context: context, card: card) { request in
                if current && !busy { trail.read(request, from: place, card: card?.open) }
            }
        }
    }

    private func section(_ page: MediaConnections.Page, index: Int) -> some View {
        let group = page.groups[index]
        return VStack(alignment: .leading, spacing: 10) {
            ConnectionHeading(group: group, index: index, count: page.groups.count, title: page.title)
            ForEach(group.items.indices, id: \.self) { i in
                row(page, group: index, item: i)
            }
            if !group.items.isEmpty && (!group.actions.isEmpty || group.interest != nil) {
                Divider().overlay(ShellPalette.line)
            }
            actions(group.actions, context: group.title)
            if let change = group.interest, session.fullAccess {
                let label = change.follow ? "Follow this connection" : "Unfollow"
                Button { follow(change) } label: {
                    Label(label, systemImage: change.follow ? "bookmark" : "bookmark.slash")
                        .font(.callout.weight(.semibold)).frame(minHeight: 44)
                }
                .accessibilityLabel("\(label), \(group.title)")
            }
        }
    }

    private func row(_ page: MediaConnections.Page, group index: Int, item position: Int) -> some View {
        let group = page.groups[index]
        let card = group.items[position]
        let place = MediaConnections.Place(group: index, item: position, route: card.open?.route)
        let path = group.kind == "path"
        let canTurn = !path && card.open?.route != nil && !card.actions.isEmpty
        return VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 10) {
                if path { ConnectionStep(index: position, count: group.items.count) }
                VStack(alignment: .leading, spacing: 8) {
                    if position > 0, let primary = group.primary {
                        ConnectionFacts(block: primary)
                    }
                    ConnectionTitle(card: card, images: images, canTurn: canTurn, expanded: turned == place,
                                    turn: { toggle(place) }, details: { open(card, at: place) },
                                    hasSharedFacts: group.primary != nil)
                    if !canTurn { actions(card.actions, context: card.title, from: place, card: card) }
                }
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.leading, group.primary == nil ? 0 : 12)
            .overlay(alignment: .leading) {
                if group.primary != nil {
                    Rectangle().fill(ShellPalette.accent).frame(width: 2).accessibilityHidden(true)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .id(place)
            if canTurn && turned == place {
                ConnectionReverse(card: card, origin: page.title, reason: group.title, selected: group.primary) {
                    actions(card.actions, context: card.title, from: place, card: card)
                }
                .padding(.bottom, 6)
                .id(Expansion(place: place))
                .transition(reduceMotion ? .identity : .move(edge: .top).combined(with: .opacity))
            }
        }
    }

    private func toggle(_ place: MediaConnections.Place) {
        guard current, !busy else { return }
        withAnimation(movement) { turned = turned == place ? nil : place }
    }

    private func open(_ card: MediaConnections.Card, at place: MediaConnections.Place) {
        guard current, !busy, let route = place.route, session.scope.permits(route.library.value) else { return }
        trail.place = place
        trail.selection = route
        if !shell.open(.detail(item: route.item), caller: caller, title: card.title) {
            trail.place = nil
            trail.selection = nil
            message = "This title couldn’t be opened. Check access and try another result."
        }
    }

    private func coverage(_ c: MediaConnections.Coverage) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Divider().overlay(ShellPalette.line)
            Text("Credits in your library").font(.footnote.weight(.semibold))
            if c.movies > 0 {
                Text("\(c.moviesWithCredits)/\(c.movies) \(c.movies == 1 ? "film" : "films")")
            }
            if c.series > 0 { Text("\(c.seriesWithCredits)/\(c.series) series") }
            if c.episodes > 0 {
                Text(ConnectionCopy.episodeCredits(c))
            }
            if c.movies + c.series + c.episodes == 0 { Text("No title credits available") }
        }
        .font(.footnote)
        .foregroundStyle(ShellPalette.muted)
    }

    private func follow(_ change: MediaConnections.Interest) {
        guard current, !busy, session.fullAccess else { return }
        turned = nil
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
