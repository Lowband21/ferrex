import SwiftUI
import FerrexDesign
import ImageIO
import FerrexConnectFfi
import FerrexPresentationCore
import FerrexPresentationFfi

/// The picker and the new-library form use the same kinds. Only indexed
/// libraries have a persisted Movie/Series tab or a prepared film query.
enum LibraryTypeChoice: String, CaseIterable {
    case movies = "Movies"
    case series = "Series"
    case personal = "Personal Videos"
    case music = "Music"
    case anime = "Anime"

    init(folder: CatalogFolder) {
        switch folder.family {
        case "tvshows": self = .series
        case "movies": self = .movies
        case "music": self = .music
        case "mixed_video": self = .anime
        default: self = .personal
        }
    }

    var preset: String? {
        switch self {
        case .music: "music"
        case .anime: "mixed_video"
        default: nil
        }
    }

    @MainActor static func offered(creating: Bool, browser: CatalogBrowser?) -> [Self] {
        allCases.filter { kind in
            kind == .movies || kind == .series || (creating && browser?.canAdd(kind.preset) == true)
        }
    }
}

enum LibraryChoice: Identifiable, Equatable {
    case indexed(BrowseLibrary)
    case catalog(CatalogFolder)

    var id: String {
        switch self {
        case .indexed(let value): value.id.value
        case .catalog(let value): value.id
        }
    }

    var name: String {
        switch self {
        case .indexed(let value): value.name
        case .catalog(let value): value.name
        }
    }

    var kind: LibraryTypeChoice {
        switch self {
        case .indexed(let value): value.kind == .movies ? .movies : .series
        case .catalog(let value): LibraryTypeChoice(folder: value)
        }
    }

    @MainActor func select(in model: LibraryBrowseModel, browser: CatalogBrowser?) async {
        switch self {
        case .indexed(let value):
            browser?.deselect()
            await model.selectLibrary(value)
        case .catalog(let value):
            await browser?.select(value)
        }
    }

    @MainActor static func choices(_ ordinary: [BrowseLibrary], browser: CatalogBrowser?) -> [Self] {
        let indexed = ordinary.map(Self.indexed)
        let additions = browser?.browseLibraries ?? []
        guard !additions.isEmpty else { return indexed }
        var seen = Set(indexed.map(\.id))
        return (indexed + additions.filter { seen.insert($0.id).inserted }.map(Self.catalog)).sorted {
            let comparison = $0.name.localizedStandardCompare($1.name)
            return comparison == .orderedSame ? $0.id < $1.id : comparison == .orderedAscending
        }
    }
}

extension LiveFeatureData {
    /// Ask only while the relevant library screen is open. Old servers
    /// contribute no rows or editor options and never block ordinary reads.
    func libraryBrowser(permitted: @escaping @MainActor () -> Bool) -> CatalogBrowser? {
        guard let session, let data = try? current(session),
              let connection = try? CatalogConnection(data: data, session: session) else { return nil }
        return CatalogBrowser(connection: connection, permitted: { [weak self] in
            self?.session == session && permitted()
        }, viewing: { _, _, _, _ in false }, dismiss: {})
    }
}

/// The regular grid asks this source for the authorized, revisioned JPEG.
/// Its only retention is the currently visible SwiftUI artwork view.
@MainActor
private final class PersonalArtwork: BrowseImageSource {
    let browser: CatalogBrowser
    let screen: CatalogBrowser.Screen
    let extra: [CatalogTitle]
    init(_ browser: CatalogBrowser, _ screen: CatalogBrowser.Screen, extra: [CatalogTitle] = []) {
        self.extra = extra
        self.browser = browser
        self.screen = screen
    }

    func image(for key: BrowseImageKey) async -> UIImage? {
        guard key.category == .poster else { return nil }
        let title = screen.detail?.summary ?? screen.page?.titles.first { $0.coverPath == key.iid }
            ?? extra.first { $0.coverPath == key.iid }
        guard let title, title.coverPath == key.iid,
              let bytes = await browser.cover(title, shown: screen.visit),
              let source = CGImageSourceCreateWithData(bytes as CFData, nil),
              CGImageSourceGetType(source) as String? == "public.jpeg" else { return nil }
        let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                        kCGImageSourceCreateThumbnailWithTransform: true,
                                        kCGImageSourceThumbnailMaxPixelSize: 960]
        guard let thumbnail = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
              browser.current, !Task.isCancelled else { return nil }
        return UIImage(cgImage: thumbnail)
    }
}

private extension CatalogTitle {
    var poster: BrowseImageKey? { coverPath.map { BrowseImageKey(iid: $0, category: .poster) } }
    var card: BrowseCard {
        BrowseCard(key: target.item, title: title, subtitle: available && gapFrom != nil ? "Numbering gap" : available ? (byline ?? kind.split(separator: ".").last.map { String($0).capitalized } ?? "Media") : "Unavailable",
                   route: nil, poster: poster)
    }
}

extension CatalogBrowser.Screen {
    @MainActor var musicLayout: LibraryGrid.MusicLayout? {
        guard let titles = page?.titles, !titles.isEmpty,
              titles.allSatisfy({ $0.kind.hasPrefix("music.") }) else { return nil }
        let scheme: String
        if case .children(_, _, let ordering) = visit.route { scheme = ordering }
        else { scheme = shelf }
        if ["album", "songs"].contains(scheme),
           titles.allSatisfy({ $0.kind == "music.recording" }) { return .tracks }
        return .covers
    }

    @MainActor var feedback: FerrexFeedback? {
        guard let notice else { return nil }
        switch noticeKind {
        case .confirmation: return FerrexFeedback(notice, kind: .toast)
        case .warning: return FerrexFeedback(notice, kind: .warningToast)
        case .failedAction: return FerrexFeedback(notice)
        }
    }
}

private struct RoomControls: View {
    let room: MusicRoom
    let rooms: [MusicRoom]
    let send: (CatalogBrowser.Command) -> Void
    @State private var destination: MusicRoom?
    @State private var confirming = false

    private func action(_ label: String, _ command: RoomAction) -> some View {
        Button(label) { send(.room(room, command)) }
    }

    var body: some View {
        Menu("Music Assistant · " + room.name, systemImage: "hifispeaker") {
            action("Add to room queue", .append)
            Button("Replace room queue and play", role: .destructive) {
                destination = nil
                confirming = true
            }
            Section {
                action("Pause room", .pause)
                action("Resume room", .resume)
                action("Previous in room", .previous)
                action("Next in room", .next)
                action("Back 10 seconds", .backTen)
                action("Forward 10 seconds", .forwardTen)
                action("Stop room", .stop)
            }
            if room.volume {
                action("Volume down", .quieter)
                action("Volume up", .louder)
            }
            ForEach(rooms.filter { $0.key != room.key }, id: \.key) { to in
                Button("Move room queue to " + to.name) {
                    destination = to
                    confirming = true
                }
            }
        }
        .confirmationDialog("Replace the queue in " + (destination ?? room).name + "?",
                            isPresented: $confirming, titleVisibility: .visible) {
            if let destination {
                Button("Move queue from " + room.name, role: .destructive) {
                    send(.room(room, .transfer, destination))
                }
            } else {
                Button("Replace and play", role: .destructive) { send(.room(room, .replace)) }
            }
            Button("Cancel", role: .cancel) {}
        }
    }
}

struct PersonalLibraryContent: View {
    let browser: CatalogBrowser
    let layout: BrowseLayout
    let canPlay: Bool
    // Never merge private scroll identifiers into the shell envelope.
    @State private var viewports = BrowseViewportRetention()
    @State private var query = ""
    @State private var listsShown = false

    private func browse(_ view: String, _ screen: CatalogBrowser.Screen) {
        if view != screen.shelf && query == screen.search { query = "" }
        let text = query
        Task { await browser.act(.browse(view, text), shown: screen.visit) }
    }

    @ViewBuilder private func controls(_ screen: CatalogBrowser.Screen) -> some View {
        if case .children(_, _, let scheme) = screen.visit.route {
            HStack {
                Button("Back", systemImage: "chevron.left") {
                    Task { await browser.act(.back, shown: screen.visit) }
                }
                Text(ordering(scheme)).font(.headline)
                Spacer()
            }.padding(12)
        } else if case .titles = screen.visit.route, !browser.shelves.isEmpty || browser.animeProfile(browser.selected?.id) != nil {
            HStack {
                TextField("Search this library", text: $query)
                    .textFieldStyle(.roundedBorder).submitLabel(.search)
                    .onSubmit { browse(screen.shelf, screen) }
                Button("Search") { browse(screen.shelf, screen) }
            }.padding(.horizontal)
            if !browser.shelves.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        if screen.controls?.resumeQueue == true && canPlay {
                            Button("Resume queue") { Task { await browser.act(.resumeQueue, shown: screen.visit) } }
                                .disabled(screen.busy).buttonStyle(.bordered)
                            Button("Move playback here") { Task { await browser.act(.moveQueue, shown: screen.visit) } }
                                .disabled(screen.busy).buttonStyle(.bordered)
                        }
                        Button("Playlists") { listsShown = true }.buttonStyle(.bordered)
                        ForEach(browser.shelves, id: \.self) { name in
                            Button(name == "top" ? "Most played" : name.capitalized) { browse(name, screen) }
                                .buttonStyle(.bordered)
                                .tint(screen.shelf == name ? BrowsePalette.accent : BrowsePalette.muted)
                        }
                    }.padding(.horizontal)
                }.padding(.vertical, 8)
            }
            if let terms = screen.page?.terms, !terms.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        if !screen.search.isEmpty {
                            Button("Clear filter") {
                                query = ""
                                browse(screen.shelf, screen)
                            }
                        }
                        ForEach(terms.indices, id: \.self) { i in
                            Button(terms[i]) {
                                query = terms[i]
                                browse(screen.shelf, screen)
                            }
                            .buttonStyle(.bordered)
                            .tint(terms[i] == screen.search ? BrowsePalette.accent : BrowsePalette.muted)
                        }
                    }.padding(.horizontal)
                }.disabled(screen.busy)
            }
        }
    }

    private func ordering(_ name: String) -> String {
        switch name {
        case "album": "Tracks"
        case "folders": "Folders"
        case "season": "Seasons"
        case "episode": "Episodes"
        case "story": "Story order"
        case "broadcast": "Broadcast order"
        case "disc": "Disc order"
        case "release": "Release order"
        case "chronological": "Chronological order"
        case "absolute": "Absolute order"
        case "extras": "Optional extras"
        default: name.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    var body: some View {
        let screen = browser.screen
        let titles = screen.page?.titles ?? []
        let images = PersonalArtwork(browser, screen)
        VStack(spacing: 0) {
            controls(screen).disabled(screen.busy)
            if case .detail = screen.visit.route {
                HStack {
                    Button("Back", systemImage: "chevron.left") {
                        Task { await browser.act(.back, shown: screen.visit) }
                    }
                    Spacer()
                }
                .padding(.horizontal, 16).frame(minHeight: 52)
                BrowseRule()
                if let detail = screen.detail {
                    details(detail, screen: screen, images: images)
                }
            } else if !titles.isEmpty {
                LibraryGrid(cards: titles.map(\.card), layout: layout, images: images,
                            viewportKey: layout.label, viewports: viewports,
                            music: screen.musicLayout, canOpen: { _ in true }, canPlay: { card in
                                canPlay && titles.contains { $0.target.item == card.key && $0.available && ["personal.video", "music.recording", "film.movie", "tv.episode"].contains($0.kind) }
                            }, onPlay: { card in
                                guard let title = titles.first(where: { $0.target.item == card.key }) else { return }
                                Task { await browser.show(title, from: screen.visit, play: true) }
                            }) { card in
                    guard let title = titles.first(where: { $0.target.item == card.key }) else { return }
                    Task { await browser.show(title, from: screen.visit) }
                }
                .id(titles.first?.target.item)
                LibraryPageButtons(browser: browser, screen: screen)
            } else if !screen.busy {
                let owner = browser.managed.contains { $0.id == browser.selected?.id }
                let instruction = browser.selected?.family == "mixed_video"
                    ? "After scanning, open Review in the server console to approve new releases."
                    : "Scan the folders in Administration under Libraries."
                BrowseEmptyState(title: browser.selected?.isPrivate == true ? "No videos yet" : "No titles in this view",
                                 message: owner && screen.controls?.scan == true ? instruction : "")
                    .padding(16)
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .overlay { if screen.busy { ProgressView().padding().background(.regularMaterial, in: Circle()) } }
        .privacySensitive(browser.selected?.isPrivate == true)
        .sheet(isPresented: $listsShown) {
            if !browser.shelves.isEmpty {
                LibraryPlaylists(browser: browser, screen: screen, canPlay: canPlay)
                    .id(screen.visit.serial)
            }
        }
    }

    @ViewBuilder private func metadata(_ detail: CatalogDetail, _ screen: CatalogBrowser.Screen) -> some View {
        let target = detail.summary.target
        if let album = detail.album { Text(album) }
        if let viewer = detail.media?.viewer {
            if browser.selected?.family != "tvshows" {
                HStack {
                    Button(viewer.favorite ? "Unfavorite" : "Favorite", systemImage: viewer.favorite ? "heart.fill" : "heart") {
                        Task { await browser.act(.editViewer(!viewer.favorite, viewer.rating, viewer.lyricOffsetMs, viewer.dialogue), shown: screen.visit) }
                    }
                    Menu {
                        ForEach(0...5, id: \.self) { value in
                            Button(value == 0 ? "Clear rating" : "\(value) / 5") {
                                Task { await browser.act(.editViewer(viewer.favorite, UInt8(value), viewer.lyricOffsetMs, viewer.dialogue), shown: screen.visit) }
                            }
                        }
                    } label: { Label(viewer.rating == 0 ? "Rate" : "\(viewer.rating) / 5", systemImage: "star") }
                }.buttonStyle(.bordered).disabled(screen.busy)
            }
            if browser.selected?.family == "mixed_video" || browser.selected?.family == "tvshows", let tags = detail.media {
                let code = viewer.dialogue ?? viewer.inheritedDialogue
                let choices = dialogueChoices(audio: tags.languages, subtitles: tags.subtitles, saved: code)
                let current = choices.first(where: { $0.code == code })?.label ?? "Automatic"
                Menu {
                    ForEach(choices, id: \.code) { choice in
                        Button {
                            Task {
                                await browser.act(.editViewer(viewer.favorite, viewer.rating, viewer.lyricOffsetMs,
                                                              choice.code), shown: screen.visit)
                            }
                        } label: {
                            if choice.code == viewer.dialogue { Label(choice.label, systemImage: "checkmark") }
                            else { Text(choice.label) }
                        }
                    }
                } label: {
                    Label("Audio and subtitles · \(current)", systemImage: "captions.bubble")
                }.disabled(screen.busy)
            }
            if viewer.plays > 0 { Text("\(viewer.plays) completed plays") }
        }
        if let media = detail.media {
            if let series = media.series { Text(series) }
            if let season = media.season { Text("Season \(season)") }
            if let episode = media.episode { Text("Episode \(episode)") }
            if let number = media.absolute { Text("Absolute \(number)") }
            if let disc = media.disc { Text("Disc \(disc)") }
            if let track = media.track { Text("Track \(track)") }
            if !media.aliases.isEmpty { Text(media.aliases.joined(separator: " · ")) }
            if let synopsis = media.synopsis { Text(verbatim: synopsis).font(.body).textSelection(.enabled) }
            if !media.descriptors.isEmpty { Text(media.descriptors.joined(separator: " · ")) }
            if !media.genres.isEmpty { Text(media.genres.joined(separator: " · ")) }
            if !media.quality.isEmpty { Text(media.quality) }
            if browser.selected?.family == "music" && !media.video {
                Picker("ReplayGain", selection: Binding(
                    get: { browser.leveling }, set: { browser.leveling = $0 }
                )) {
                    Text("Off").tag(0)
                    Text("Track").tag(1)
                    Text("Album").tag(2)
                }.pickerStyle(.menu).disabled(screen.busy)
                Picker("Listening quality", selection: Binding(
                    get: { browser.audioKbps }, set: { browser.audioKbps = $0 }
                )) {
                    Text("Original").tag(nil as UInt16?)
                    Text("AAC 256 kbps").tag(UInt16(256) as UInt16?)
                    Text("AAC 128 kbps").tag(UInt16(128) as UInt16?)
                }.pickerStyle(.menu).disabled(screen.busy)
            }
            if !media.languages.isEmpty { Text("Audio · " + media.languages.joined(separator: ", ")) }
            if !media.subtitles.isEmpty { Text("Subtitles · " + media.subtitles.joined(separator: ", ")) }
            ForEach(media.rooms, id: \.key) { room in
                RoomControls(room: room, rooms: media.rooms) { command in
                    Task { await browser.act(command, shown: screen.visit) }
                }
                .id(room.key + "-" + String(screen.visit.serial))
                .disabled(screen.busy)
            }
            ForEach(Array(detail.themes.enumerated()), id: \.offset) { _, credit in
                Button(["Music", credit.role, credit.song.title, credit.song.byline].compactMap { $0 }.joined(separator: " · ")) {
                    Task { await browser.revealTheme(credit, shown: screen.visit) }
                }
            }
            ForEach(media.related, id: \.item) { related in
                let kind = detail.summary.kind == "music.release" ? "Edition" : detail.summary.kind == "tv.episode" ? "Version" : (related.video ? "Video" : "Audio")
                let cut = detail.summary.kind == "music.release" ? "View track list" : related.sameTimeline ? "Linked timing" : "Separate cut"
                Button([kind, related.title, cut].joined(separator: " · ")) {
                    let route = CatalogRoute.detail(library: target.library, item: related.item)
                    Task { await browser.act(.go(route), shown: screen.visit) }
                }
            }
        }
        if detail.summary.kind.hasPrefix("music."), detail.summary.kind != "music.folder" {
            Button("Start radio", systemImage: "dot.radiowaves.left.and.right") {
                Task { await browser.act(.order("radio"), shown: screen.visit) }
            }.disabled(!canPlay || screen.busy)
        }
        if detail.summary.kind == "tv.series", browser.selected?.family == "mixed_video",
           let viewer = detail.media?.viewer {
            Button(viewer.hideEpisodeTitles ? "Show unwatched titles and images" : "Hide unwatched titles and images",
                   systemImage: viewer.hideEpisodeTitles ? "eye" : "eye.slash") {
                Task { await browser.act(.episodeTitles, shown: screen.visit) }
            }.disabled(screen.busy)
        }
        if let order = catalogPrimaryOrder(available: detail.orderings, preference: detail.media?.viewer?.watchOrder) {
            let profile = browser.selected?.family == "tvshows"
            if ["tv.series", "tv.franchise"].contains(detail.summary.kind), profile || browser.selected?.family == "mixed_video" {
                let choices = detail.orderings.filter { $0 != "season" && $0 != "extras" }
                if !choices.isEmpty {
                    Menu((profile ? "Up Next · " : "Play and Up Next · ") + ordering(order)) {
                        ForEach(choices, id: \.self) { choice in
                            Button(ordering(choice)) {
                                Task { await browser.act(.chooseOrder(choice), shown: screen.visit) }
                            }
                        }
                    }.disabled(screen.busy)
                }
            }
            if !profile {
                let label = order == "album" ? "Play album" : order == "episode" ? "Play season" : "Play " + ordering(order).lowercased()
                Button(label, systemImage: "play.fill") {
                    Task { await browser.act(.order(order), shown: screen.visit) }
                }.buttonStyle(.borderedProminent).disabled(!canPlay || screen.busy)
            }
        }
        ForEach(detail.orderings, id: \.self) { scheme in
            Button(ordering(scheme), systemImage: "list.bullet") {
                let route = CatalogRoute.children(library: target.library, parent: target.item, scheme: scheme)
                Task { await browser.act(.go(route), shown: screen.visit) }
            }.buttonStyle(.bordered).disabled(screen.busy)
        }
    }

    private func details(_ detail: CatalogDetail, screen: CatalogBrowser.Screen, images: PersonalArtwork) -> some View {
        let title = detail.summary
        let audio = title.kind == "music.recording" && detail.media?.video != true
        let action = catalogAction(kind: title.kind, available: title.available, audio: true, video: true)
        let playable = canPlay && detail.choices.contains { $0.playable } && (!browser.shelves.isEmpty || action == .video || action == .audio ||
            (browser.animeProfile(browser.selected?.id) != nil && action == .viewing))
        return PageScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let key = title.poster {
                    BrowseArtwork(key: key, images: images)
                        .aspectRatio(title.kind.hasPrefix("music.") ? 1.0 : 2.0 / 3.0, contentMode: .fit)
                        .frame(maxWidth: .infinity, maxHeight: 260)
                }
                Text(title.title).font(.title2.bold())
                if let date = detail.publishedOn { Text(date).foregroundStyle(BrowsePalette.muted) }
                if let alias = detail.collectionVideo, ["film.movie", "tv.series"].contains(title.kind),
                   let features = browser.listeningStore?.features, features.canSaveCollections {
                    Button("Save to collection", systemImage: "square.stack.badge.plus") {
                        guard browser.current, browser.screen.visit == screen.visit,
                              browser.screen.detail?.collectionVideo == alias else { return }
                        let key = ItemKey(kind: title.kind == "film.movie" ? .movie : .series,
                                          media: alias, series: nil, library: title.target.library)
                        features.openSave(for: key, title: title.title)
                    }.buttonStyle(.bordered).disabled(screen.busy)
                }
                if !detail.choices.isEmpty {
                    let label = title.kind == "music.recording" ? (detail.media?.video == true ? "Watch" : "Listen") : "Play or resume"
                    Button(playable ? label : action == .unsupported ? "Unsupported" : "Unavailable",
                           systemImage: "play.fill") {
                        Task { await browser.act(.play(replay: audio), shown: screen.visit) }
                    }.buttonStyle(.ferrexFilled).disabled(!playable || screen.busy)
                }
                if let device = browser.downloads, (screen.controls?.offlineDays ?? 0) > 0,
                   browser.selected?.family == "music" || browser.selected?.family == "mixed_video" ||
                       (screen.controls?.profileDownloads == true && screen.controls?.animeProfiles.contains(title.target.library) == true &&
                        detail.choices.first(where: { $0.available && $0.playable })?.wholeFile == true),
                   detail.choices.contains(where: { $0.available && $0.playable }) || detail.orderings.contains("album") {
                    Button(detail.orderings.contains("album") ? "Download album" : "Download",
                           systemImage: "arrow.down.circle") { browser.download(detail) }
                        .disabled(screen.busy || device.transferring || device.player != nil)
                    if let notice = device.notice {
                        Button { device.presenting = true } label: {
                            Text(notice + (device.percent.map { " · \($0)%" } ?? "")).font(.caption)
                        }
                    }
                }
                if !browser.shelves.isEmpty {
                    Button("Playlists", systemImage: "music.note.list") { listsShown = true }
                }
                if browser.canEnqueue(detail) {
                    HStack {
                        Button("Play next", systemImage: "text.insert") {
                            Task { await browser.enqueue(screen.visit, next: true) }
                        }
                        Button("Add to queue", systemImage: "text.append") {
                            Task { await browser.enqueue(screen.visit, next: false) }
                        }
                    }.buttonStyle(.bordered)
                }
                metadata(detail, screen)
                if playable && (!audio || (detail.media?.viewer?.positionMs ?? 0) > 0) {
                    Button(audio ? "Resume track" : "Play from start") {
                        Task { await browser.act(.play(replay: !audio), shown: screen.visit) }
                    }.disabled(screen.busy)
                }
                ForEach(detail.choices, id: \.rendition) { choice in
                    Text([choice.label, choice.content.replacingOccurrences(of: "_", with: " "),
                          !choice.available ? "Unavailable" : choice.playable ? nil : "Unsupported playback"]
                        .compactMap { $0 }.joined(separator: " · "))
                }
                ForEach(detail.credits.indices, id: \.self) { index in
                    Text(detail.credits[index].name + " · " + detail.credits[index].role)
                }
            }.frame(maxWidth: .infinity, alignment: .leading).padding(16)
        }
    }
}

struct PersonalPlayback: View {
    let browser: CatalogBrowser
    let phase: ScenePhase
    var minimize: (@MainActor () -> Void)? = nil

    var body: some View {
        let screen = browser.screen
        if let player = screen.playback, browser.current {
            CatalogPlayerScreen(player: player, title: screen.detail?.summary.title ?? "", phase: phase,
                notes: screen.detail?.media, privateFolder: browser.selected?.isPrivate == true,
                order: screen.order, send: { command in
                    Task { await browser.act(command, shown: screen.visit) }
                }, saveTiming: { await browser.saveTiming($0, visit: screen.visit, player: player) },
                minimize: minimize,
                back: { Task { await browser.act(.back, shown: screen.visit) } }, revoke: {
                    if browser.screen.playback === player { browser.revoke() }
                })
                .id(ObjectIdentifier(player))
                .overlay { if browser.selected?.isPrivate == true && phase != .active { Color.black.ignoresSafeArea() } }
                .interactiveDismissDisabled()
        }
    }
}

struct LibraryPageButtons: View {
    let browser: CatalogBrowser
    let screen: CatalogBrowser.Screen

    var body: some View {
        if screen.earlier || screen.more {
            HStack {
                Button("Previous") { Task { await browser.act(.previous, shown: screen.visit) } }.disabled(!screen.earlier)
                Spacer()
                Button("Next") { Task { await browser.act(.next, shown: screen.visit) } }.disabled(!screen.more)
            }
            .padding(.horizontal).frame(minHeight: 44)
            .buttonStyle(.borderless).disabled(screen.busy)
        }
    }
}

/// Keep unsaved edits and continuations on this visit. Switching accounts,
/// changing libraries or leaving this sheet drops the form and its rows.
private struct LibraryPlaylists: View {
    let browser: CatalogBrowser
    let screen: CatalogBrowser.Screen
    let canPlay: Bool
    @Environment(\.dismiss) private var dismiss
    @State private var page: CatalogPlaylists?
    @State private var next: CatalogRequestHandle?
    @State private var list: CatalogPlaylist?
    @State private var busy = false
    @State private var notice: String?
    @State private var pickedEntry: String?
    @State private var name = ""
    @State private var confirming = false
    @State private var minimum: UInt8 = 0
    @State private var favorites = false

    private var active: CatalogTarget? {
        guard let detail = screen.detail, !detail.choices.isEmpty else { return nil }
        return detail.summary.target
    }

    private var smartView: String {
        switch screen.shelf {
        case "favorites", "top", "videos", "rated", "recent", "unplayed", "resume", "films", "episodes", "songs",
             "composers", "conductors", "performers", "labels", "years", "works", "codecs", "genres",
             "studios", "premieres", "formats", "staff", "cast", "languages", "subtitles":
            return screen.shelf
        default: return browser.selected?.family == "music" ? "songs" : "all"
        }
    }

    private var valid: Bool {
        !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && name.utf8.count <= 256
    }

    private func send(_ action: CatalogListAction, continuation: CatalogRequestHandle? = nil) {
        guard !busy, browser.screen.visit == screen.visit else { return }
        busy = true
        notice = nil
        confirming = false
        Task { @MainActor in
            defer { busy = false }
            do {
                var answer = try await browser.playlists(action, shown: screen.visit, nextPage: continuation)
                let selected: CatalogPlaylist?
                switch action {
                case .index: selected = nil
                case .read: selected = answer.0.lists.first
                case .delete:
                    answer = try await browser.playlists(.index, shown: screen.visit)
                    selected = nil
                default:
                    guard let saved = answer.0.lists.first else { throw FeatureRequestError.Invalid }
                    answer = try await browser.playlists(.read(list: saved), shown: screen.visit)
                    selected = saved
                }
                list = selected
                name = selected?.name ?? ""
                page = answer.0
                next = answer.1
            } catch {
                notice = "Could not open or save this playlist. Refresh the list before trying again."
            }
        }
    }

    private func play(_ selected: CatalogPlaylist, entry: String?) {
        guard canPlay, !busy else { return }
        if entry == nil, selected.access != nil {
            guard browser.tunePlaylist(selected, shown: screen.visit) else {
                notice = "Group listening is unavailable. Check your connection and leave any other party first."
                return
            }
            dismiss()
            return
        }
        dismiss()
        Task { await browser.playPlaylist(selected, entry: entry, shown: screen.visit) }
    }

    @ViewBuilder private var creation: some View {
        Section("New playlist") {
            TextField("Playlist name", text: $name)
            Button(active == nil ? "Create playlist" : "Create and add this title") {
                send(.create(name: name, items: active.map { [$0] } ?? [], rule: nil))
            }.disabled(!valid)
            let queue = browser.queuedTitles
            if !queue.isEmpty {
                Button("Save queue") { send(.create(name: name, items: queue, rule: nil)) }.disabled(!valid)
            }
        }
        Section("Smart playlist") {
            Text(screen.search.isEmpty ? smartView.capitalized : "\(smartView.capitalized) · \(screen.search)")
            Toggle("Favorites only", isOn: $favorites)
            Stepper(minimum == 0 ? "Any rating" : "At least \(minimum) stars", value: $minimum, in: 0...5)
            Button("Save smart playlist") {
                let rule = CatalogRule(view: smartView, query: screen.search, minimumRating: minimum,
                                       favoritesOnly: favorites, unplayedOnly: false)
                send(.create(name: name, items: [], rule: rule))
            }.disabled(!valid)
        }
        Section("Saved playlists") {
            if let page, page.lists.isEmpty { Text("No playlists yet.") }
            ForEach(page?.lists ?? [], id: \.id) { row in
                HStack {
                    Button {
                        send(.read(list: row))
                    } label: {
                        VStack(alignment: .leading) {
                            Text(row.name)
                            if row.imported { Text("Imported").font(.caption) }
                            if let access = row.access, access.visibility != "private" {
                                Text(access.visibility.capitalized).font(.caption)
                            }
                            else if row.rule != nil || row.access?.smart == true { Text("Smart").font(.caption) }
                        }
                    }.buttonStyle(.borderless)
                    Spacer()
                    if let active, !row.imported, row.access?.owner != false, row.rule == nil {
                        Button("Add") { send(.append(list: row, items: [active])) }.buttonStyle(.bordered)
                    }
                }
            }
        }
    }

    @ViewBuilder private func contents(_ selected: CatalogPlaylist) -> some View {
        Section {
            let group = selected.access != nil
            let label = selected.access?.visibility == "private" ? "Play on my devices" : (group ? "Play together" : "Play all")
            Button(label, systemImage: "play.fill") { play(selected, entry: nil) }
                .disabled(!canPlay || busy || (!group && page?.entries.isEmpty != false))
            if (screen.controls?.offlineDays ?? 0) > 0, let device = browser.downloads {
                Button("Download playlist", systemImage: "arrow.down.circle") { browser.downloadPlaylist(selected) }
                    .disabled(device.transferring || page?.entries.isEmpty != false)
                if let notice = device.notice { Text(notice).font(.caption) }
            }
            if let access = selected.access {
                if access.smart {
                    Text(access.owner
                         ? "Sharing uses your current filters at each group start. The changing track list can reveal what you listen to."
                         : "The owner’s filters set the order when the group starts.").font(.caption)
                }
                if access.owner,
                   let features = browser.listeningStore?.features, let session = features.session, session.fullAccess {
                    VisibilityButton(features: features, session: session,
                                     item: .playlist(selected.library, selected.id, selected.revision),
                                     title: selected.name, current: ItemVisibility(rawValue: access.visibility)) {
                        send(.index)
                    }.disabled(busy)
                }
                let mode = access.visibility == "private" ? "My devices"
                    : (access.sharedProgress ? "Shared controls" : "First listener controls playback")
                let history = access.recordListens ? "Library history" : "Independent history"
                Text(mode + " · " + history).font(.caption)
            }
            if !selected.imported, selected.access?.owner != false {
                TextField("Playlist name", text: $name)
                Button("Rename") { send(.rename(list: selected, name: name)) }.disabled(!valid)
                Button("Delete playlist", role: .destructive) { confirming = true }
                    .confirmationDialog("Delete this playlist?", isPresented: $confirming) {
                        Button("Delete playlist", role: .destructive) { send(.delete(list: selected)) }
                    }
            }
        }
        Section {
            let entries = page?.entries ?? []
            if entries.isEmpty, !busy {
                    Text(selected.access != nil
                         ? "The saved list is empty. You can still join a group in progress."
                         : "This playlist is empty.")
                }
            ForEach(Array(entries.enumerated()), id: \.element.id) { index, row in
                HStack {
                    Button(row.title.title + (row.title.byline.map { " · " + $0 } ?? "") + (row.title.available ? "" : " · Unavailable")) {
                        if selected.access != nil {
                            pickedEntry = row.id
                        } else {
                            play(selected, entry: row.id)
                        }
                    }.buttonStyle(.borderless).disabled(!canPlay || !row.title.available)
                    .confirmationDialog(row.title.title, isPresented: Binding(
                        get: { pickedEntry == row.id }, set: { if !$0 { pickedEntry = nil } }), titleVisibility: .visible) {
                        Button("Join") { play(selected, entry: nil) }
                        Button("Play on my own") { play(selected, entry: row.id) }
                        Button("Cancel", role: .cancel) { pickedEntry = nil }
                    } message: {
                        Text("Join at the group’s current track, or start here on this device. Joining won’t change what others hear.")
                    }
                    Spacer()
                    if !selected.imported, selected.access?.owner != false, selected.rule == nil {
                        Menu {
                            if index > 0 {
                                Button("Move up") {
                                    send(.move(list: selected, entry: row.id, before: entries[index - 1].id))
                                }
                            }
                            Button("Move to end") { send(.move(list: selected, entry: row.id, before: nil)) }
                            Button("Remove", role: .destructive) { send(.remove(list: selected, entry: row.id)) }
                        } label: { Image(systemName: "ellipsis.circle") }
                        .accessibilityLabel("Edit \(row.title.title)")
                    }
                }
            }
        }
    }

    var body: some View {
        NavigationStack {
            FerrexList {
                if let notice { Text(notice).foregroundStyle(.secondary) }
                if let list { contents(list) } else { creation }
                if let next {
                    Button("Next page") {
                        send(list.map { .read(list: $0) } ?? .index, continuation: next)
                    }
                }
            }
            .disabled(busy)
            .navigationTitle(list?.name ?? "Playlists")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(list == nil ? "Refresh" : "All playlists") { send(.index) }.disabled(busy)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }.disabled(busy)
                }
            }
            .overlay { if busy { ProgressView() } }
        }
        .interactiveDismissDisabled(busy)
        .task { send(.index) }
    }
}

/// A qualified suggestion always enters the standard library detail on
/// a newly verified session. Artwork uses the same scoped loader as Browse.
struct CatalogDiscoveries: View {
    let store: BrowseStore
    let navigator: any BrowseNavigator
    let term: String?
    @State private var browser: CatalogBrowser?
    @State private var rows = [CatalogShelf]()
    @State private var loaded: String?
    @State private var active = 0
    @State private var failed = false
    @State private var retry = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let browser, browser.current, loaded == term {
                if failed {
                    Button("Retry music and anime") { retry &+= 1 }
                } else if rows.indices.contains(active) {
                    headings
                    cards(rows[active], browser)
                }
            }
        }
        .padding(.horizontal, 16)
        .id(retry)
        .task(id: term) { await load() }
        .onServerReturn { if failed || browser?.current != true { Task { await load() } } }
        .onDisappear { browser?.close() }
    }

    @ViewBuilder private var headings: some View {
        if rows.count == 1 {
            Text(rows[0].label).font(.headline)
        } else {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 14) {
                    ForEach(Array(rows.enumerated()), id: \.element.key) { index, row in
                        Button(row.label) { active = index }
                            .font(.subheadline.weight(index == active ? .bold : .regular))
                            .foregroundStyle(index == active ? BrowsePalette.text : BrowsePalette.muted)
                            .accessibilityAddTraits(index == active ? .isSelected : [])
                    }
                }
            }
        }
    }

    private func cards(_ shelf: CatalogShelf, _ source: CatalogBrowser) -> some View {
        let images = PersonalArtwork(source, source.screen, extra: shelf.titles)
        return ScrollView(.horizontal, showsIndicators: false) {
            LazyHStack(spacing: 12) {
                ForEach(Array(shelf.titles.enumerated()), id: \.offset) { _, title in
                    if let folder = source.browseLibraries.first(where: { !$0.isPrivate && $0.id == title.target.library }) {
                        Button {
                            guard loaded == term, browser === source, source.current,
                                  let shell = (navigator as? PhoneShellBrowseNavigator)?.shell,
                                  shell.isCurrent(navigator.caller) else { return }
                            store.selectedCatalogTitle = title.target
                            shell.select(.libraries)
                        } label: {
                            HStack(spacing: 10) {
                                if let key = title.poster {
                                    BrowseArtwork(key: key, images: images).frame(width: 52, height: 52)
                                }
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(title.title).font(.headline).lineLimit(1)
                                    Text(title.byline ?? folder.name).font(.caption).foregroundStyle(BrowsePalette.muted).lineLimit(1)
                                }
                            }.frame(width: 218, height: 62, alignment: .leading)
                        }.buttonStyle(.plain)
                    }
                }
            }
        }.id(shelf.key)
    }

    private func load() async {
        let query = term?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard query == nil || (query?.utf8.count ?? 0) <= 256 else { return }
        rows = []
        failed = false
        active = 0
        do {
            if term != nil { try await Task.sleep(for: .milliseconds(300)) }
            if browser?.current != true {
                let caller = navigator.caller
                guard let features = store.features, let session = features.session else { return }
                browser = features.libraryBrowser { [weak store] in
                    store?.authority == session.scope.authority && navigator.caller == caller
                }
            }
            guard let source = browser, source.current else { return }
            let result = try await source.discoveries(query)
            guard !Task.isCancelled, source.current, browser === source else { return }
            loaded = term
            rows = result
        } catch {
            guard !Task.isCancelled else { return }
            loaded = term
            failed = true
        }
    }
}
