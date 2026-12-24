import SwiftUI
import ImageIO
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// Lives above the ordinary library grid, including when there are no film
/// libraries. A newly verified interval always starts in a new directory.
struct CatalogHost: View {
    let store: BrowseStore
    let features: LiveFeatureData
    let navigator: any BrowseNavigator
    let dismiss: @MainActor () -> Void
    @State private var browser: CatalogBrowser?
    @Environment(\.scenePhase) private var phase

    var body: some View {
        Group {
            if let browser, features.session != nil, browser.current {
                CatalogScreen(browser: browser, canPlay: store.catalogPlayer?.acceptsCatalogStart == true, phase: phase)
                    .id(ObjectIdentifier(browser))
            } else {
                ContentUnavailableView {
                    Label("Waiting for library access", systemImage: "lock")
                } actions: {
                    Button("Close", action: dismiss)
                }
            }
        }
        .overlay { if phase != .active { Color.black.ignoresSafeArea() } }
        .interactiveDismissDisabled()
        .task(id: features.session?.generation) {
            browser?.close()
            browser = nil
            guard let session = features.session, let data = try? features.current(session),
                  let connection = try? CatalogConnection(data: data, session: session) else { return }
            let caller = navigator.caller
            let next = CatalogBrowser(connection: connection, permitted: { [weak features, weak store] in
                features?.session == session && store?.authority == session.scope.authority &&
                    navigator.caller == caller && store?.catalogPlayer?.presented != true
            }, viewing: { [weak store] route, file, title, current in
                guard let store, current(), navigator.caller == caller else { return false }
                if let file {
                    guard let player = store.catalogPlayer else { return false }
                    return await player.playCatalogTitle(route, file: file, caller: caller, current: current)
                }
                navigator.openDetail(route, title: title, caller: caller, leaving: store.anchor(for: .libraries))
                return true
            }, dismiss: dismiss)
            browser = next
            await next.watch()
        }
        .onDisappear { browser?.close() }
    }
}

struct CatalogScreen: View {
    let browser: CatalogBrowser
    let canPlay: Bool
    let phase: ScenePhase

    var body: some View {
        let screen = browser.screen
        let send: @MainActor (CatalogBrowser.Command) -> Void = { command in
            Task { await browser.act(command, shown: screen.visit) }
        }
        if let player = screen.playback {
            CatalogPlayerScreen(player: player, title: screen.detail?.summary.title ?? "", phase: phase,
                back: { send(.back) }, revoke: {
                    if browser.screen.playback === player { browser.revoke() }
                })
        } else {
            NavigationStack {
                CatalogList(browser: browser, screen: screen, canPlay: canPlay, send: send)
                    .id(screen.visit.route)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .topBarLeading) {
                            Button(screen.visit.route == .libraries ? "Close" : "Back") { send(.back) }
                        }
                        ToolbarItem(placement: .topBarTrailing) {
                            Button("Refresh", systemImage: "arrow.clockwise") { send(.refresh) }
                                .disabled(screen.busy)
                        }
                    }
            }
            .privacySensitive()
        }
    }
}

private struct CatalogList: View {
    let browser: CatalogBrowser
    let screen: CatalogBrowser.Screen
    let canPlay: Bool
    let send: @MainActor (CatalogBrowser.Command) -> Void
    @State private var name = ""
    @State private var selected = [String]()
    @State private var username = ""

    private var heading: String {
        switch screen.visit.route {
        case .libraries: "Catalog"
        case .create: "New Personal Videos library"
        case .sharing: "Manage access"
        case .children(_, _, let scheme): scheme == "season" ? "Seasons" : "Episodes"
        case .titles(let library), .detail(let library, _):
            screen.libraries.first { $0.id == library }?.name ?? "Library"
        case .playing: "Playback"
        }
    }
    var body: some View {
        List {
            if let notice = screen.notice { Text(notice).foregroundStyle(.secondary) }
            switch screen.visit.route {
            case .libraries: directory
            case .create: folders
            case .titles(let library), .children(let library, _, _): titles(library)
            case .sharing: sharing
            case .detail: if let detail = screen.detail { details(detail) }
            case .playing: EmptyView()
            }
            if screen.earlier || screen.more {
                HStack {
                    Button("Previous") { send(.previous) }.disabled(!screen.earlier)
                    Spacer()
                    Button("Next") { send(.next) }.disabled(!screen.more)
                }
                .buttonStyle(.borderless)
            }
        }
        .navigationTitle(heading)
        .disabled(screen.busy)
        .overlay(alignment: .top) { if screen.busy { ProgressView() } }
    }

    @ViewBuilder private var directory: some View {
        if screen.controls?.create == true {
            Button("New Personal Videos library", systemImage: "folder.badge.plus") { send(.go(.create)) }
                .accessibilityIdentifier("catalog.new")
        }
        if screen.libraries.isEmpty && !screen.busy && screen.controls != nil { Text("No libraries available.") }
        ForEach(screen.libraries, id: \.id) { folder in
            Button { send(.go(.titles(library: folder.id))) } label: {
                HStack {
                    Image(systemName: folder.isPrivate ? "lock.fill" : "rectangle.stack")
                    VStack(alignment: .leading, spacing: 4) {
                        Text(folder.name).font(.headline)
                        Text(subtitle(folder)).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Image(systemName: "chevron.right").foregroundStyle(.secondary)
                }.contentShape(Rectangle())
            }
            .buttonStyle(.plain).disabled(!folder.enabled)
        }
    }

    private func subtitle(_ folder: CatalogFolder) -> String {
        if !folder.enabled { return "Unavailable" }
        if screen.controls?.owned.contains(folder.id) == true { return "Private · You manage access" }
        return folder.isPrivate ? "Shared with you" : folder.family.replacingOccurrences(of: "_", with: " ").capitalized
    }

    @ViewBuilder private var folders: some View {
        Section {
            TextField("Library name", text: $name)
            ForEach(selected, id: \.self) { path in
                HStack {
                    Text(path)
                    Spacer()
                    Button("Remove") { selected.removeAll { $0 == path } }.buttonStyle(.borderless)
                }
            }
            Button("Create private library") { send(.create(name, selected)) }
                .disabled(selected.isEmpty || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        } footer: {
            Text("Only you can see the library until you grant access. Ferrex reads the original files in place.")
        }
        Section("Server folders /" + screen.parent) {
            if !screen.parent.isEmpty {
                Button("Up one folder", systemImage: "arrow.up") {
                    send(.folders(screen.parent.split(separator: "/").dropLast().joined(separator: "/")))
                }
            }
            if screen.sources.isEmpty && !screen.busy { Text("No folders here. Go up to select this folder.") }
            ForEach(screen.sources, id: \.name) { source in
                let path = [screen.parent, source.name].filter { !$0.isEmpty }.joined(separator: "/")
                HStack(spacing: 12) {
                    Button { send(.folders(path)) } label: {
                        Label(source.name, systemImage: "folder").frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if source.selectable {
                        Button(selected.contains(path) ? "Remove" : "Choose") {
                            if selected.contains(path) { selected.removeAll { $0 == path } }
                            else { selected.append(path) }
                        }
                    } else { Text("Contains another library").font(.caption) }
                }
                .buttonStyle(.borderless)
            }
        }
    }

    @ViewBuilder private var sharing: some View {
        Section {
            TextField("Exact username", text: $username).autocorrectionDisabled().textInputAutocapitalization(.never)
            Button(username.isEmpty ? "List accounts" : "Find account") { send(.people(username)) }
        } footer: {
            Text("Share with a server account. Other library restrictions still apply.")
        }
        if !screen.busy && screen.people.isEmpty { Text("No accounts found.") }
        ForEach(screen.people, id: \.accountId) { account in
            HStack {
                VStack(alignment: .leading) {
                    Text(account.username)
                    Text(account.eligible ? (account.shared ? "Has access" : "No access") : "Restricted by server policy")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(account.shared ? "Revoke" : "Grant") { send(.share(account)) }
                    .disabled(!account.shared && !account.eligible).buttonStyle(.bordered)
            }
        }
    }

    @ViewBuilder private func titles(_ id: String) -> some View {
        let owner = screen.controls?.owned.contains(id) == true
        if owner {
            Section {
                if screen.controls?.scan == true {
                    Button("Scan folders", systemImage: "arrow.triangle.2.circlepath") { send(.scan) }
                }
                Button("Manage access", systemImage: "person.2") { send(.go(.sharing(library: id))) }
            }
        }
        if screen.page?.titles.isEmpty == true && !screen.busy {
            Text(owner ? "Scan your folders to find videos." : "No titles yet.")
        }
        ForEach(screen.page?.titles ?? [], id: \.target.item) { title in
            Button { send(.go(.detail(library: title.target.library, item: title.target.item))) } label: {
                HStack(spacing: 12) {
                    cover(title).frame(width: 112, height: 76).clipShape(RoundedRectangle(cornerRadius: 8))
                    VStack(alignment: .leading, spacing: 4) {
                        Text(title.title).font(.headline)
                        Text(title.available ? kind(title) : "Unavailable").font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Image(systemName: "chevron.right").foregroundStyle(.secondary)
                }.contentShape(Rectangle())
            }.buttonStyle(.plain)
        }
    }

    private func kind(_ title: CatalogTitle) -> String {
        title.kind.split(separator: ".").last.map { String($0).capitalized } ?? "Title"
    }

    @ViewBuilder private func details(_ detail: CatalogDetail) -> some View {
        let title = detail.summary
        let action = catalogAction(kind: title.kind, available: title.available, audio: true, video: true)
        let playable = canPlay && detail.choices.contains { $0.playable } &&
            [CatalogAction.audio, .video, .viewing].contains(action)
        if title.coverPath != nil { cover(title).frame(maxWidth: .infinity).frame(height: 220) }
        Section {
            Text(title.title).font(.title2.bold())
            Text([kind(title), detail.publishedOn, detail.album].compactMap { $0 }.joined(separator: " · "))
                .foregroundStyle(.secondary)
            if action != .episodes {
                Button(action == .unsupported ? "Unsupported" : playable ? "Play or resume" : "Unavailable",
                       systemImage: "play.fill") { send(.play(replay: false)) }.disabled(!playable)
                if playable && action != .viewing {
                    Button("Play from start") { send(.play(replay: true)) }
                }
            }
            if action == .viewing || action == .episodes {
                let seasons = title.kind == "tv.series"
                let order = seasons ? "season" : "episode"
                if action == .episodes && detail.orderings.contains(order) {
                    Button(seasons ? "Browse seasons" : "Browse episodes") {
                        send(.go(.children(library: title.target.library, parent: title.target.item, scheme: order)))
                    }
                }
                Button("Full details") { send(.inspect) }
            }
        }
        ForEach(detail.choices, id: \.rendition) { choice in
            Text([choice.label, choice.content.replacingOccurrences(of: "_", with: " "),
                  !choice.available ? "Unavailable" : choice.playable ? nil : "Unsupported playback"].compactMap { $0 }.joined(separator: " · "))
        }
        ForEach(detail.credits.indices, id: \.self) { index in
            Text(detail.credits[index].name + " · " + detail.credits[index].role)
        }
    }

    private func cover(_ title: CatalogTitle) -> some View {
        CatalogCover(browser: browser, title: title, visit: screen.visit)
            .id(title.coverPath)
    }
}

private struct CatalogCover: View {
    let browser: CatalogBrowser
    let title: CatalogTitle
    let visit: CatalogVisit
    @State private var image: UIImage?

    var body: some View {
        Group {
            if let image { Image(uiImage: image).resizable().scaledToFit() }
            else { Image(systemName: "film").font(.title).foregroundStyle(.secondary) }
        }
        .accessibilityHidden(true)
        .task(id: visit.serial) {
            guard image == nil, let bytes = await browser.cover(title, shown: visit),
                  let source = CGImageSourceCreateWithData(bytes as CFData, nil),
                  CGImageSourceGetType(source) as String? == "public.jpeg" else { return }
            let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                            kCGImageSourceCreateThumbnailWithTransform: true,
                                            kCGImageSourceThumbnailMaxPixelSize: 960]
            if let thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
               browser.current, !Task.isCancelled { image = UIImage(cgImage: thumbnail) }
        }
    }
}
