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

    @MainActor static func offered(creating: Bool, browser: CatalogBrowser?) -> [Self] {
        creating && browser?.canCreate == true ? allCases : [.movies, .series]
    }
}

enum LibraryChoice: Identifiable, Equatable {
    case indexed(BrowseLibrary)
    case personal(CatalogFolder)

    var id: String {
        switch self {
        case .indexed(let value): value.id.value
        case .personal(let value): value.id
        }
    }

    var name: String {
        switch self {
        case .indexed(let value): value.name
        case .personal(let value): value.name
        }
    }

    var kind: LibraryTypeChoice {
        switch self {
        case .indexed(let value): value.kind == .movies ? .movies : .series
        case .personal: .personal
        }
    }

    @MainActor func select(in model: LibraryBrowseModel, browser: CatalogBrowser?) async {
        switch self {
        case .indexed(let value):
            browser?.deselect()
            await model.selectLibrary(value)
        case .personal(let value):
            await browser?.select(value)
        }
    }

    @MainActor static func choices(_ ordinary: [BrowseLibrary], browser: CatalogBrowser?) -> [Self] {
        let indexed = ordinary.map(Self.indexed)
        let additions = browser?.personalLibraries ?? []
        guard !additions.isEmpty else { return indexed }
        var seen = Set(indexed.map(\.id))
        return (indexed + additions.filter { seen.insert($0.id).inserted }.map(Self.personal)).sorted {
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
    init(_ browser: CatalogBrowser, _ screen: CatalogBrowser.Screen) {
        self.browser = browser
        self.screen = screen
    }

    func image(for key: BrowseImageKey) async -> UIImage? {
        guard key.category == .poster else { return nil }
        let title = screen.detail?.summary ?? screen.page?.titles.first { $0.coverPath == key.iid }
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
        BrowseCard(key: target.item, title: title, subtitle: available ? "Video" : "Unavailable",
                   route: nil, poster: poster)
    }
}

extension CatalogBrowser.Screen {
    @MainActor var feedback: FerrexFeedback? {
        guard let notice else { return nil }
        switch noticeKind {
        case .confirmation: return FerrexFeedback(notice, kind: .toast)
        case .warning: return FerrexFeedback(notice, kind: .warningToast)
        case .failedAction: return FerrexFeedback(notice)
        }
    }
}

struct PersonalLibraryContent: View {
    let browser: CatalogBrowser
    let layout: BrowseLayout
    let canPlay: Bool
    // Never merge private scroll identifiers into the shell envelope.
    @State private var viewports = BrowseViewportRetention()

    var body: some View {
        let screen = browser.screen
        let titles = screen.page?.titles ?? []
        let images = PersonalArtwork(browser, screen)
        VStack(spacing: 0) {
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
                            canOpen: { _ in true }, canPlay: { card in
                                canPlay && titles.contains { $0.target.item == card.key && $0.available && $0.kind == "personal.video" }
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
                BrowseEmptyState(title: "No videos yet",
                                 message: owner && screen.controls?.scan == true ? "Scan the folders in Administration under Libraries." : "")
                    .padding(16)
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .overlay { if screen.busy { ProgressView().padding().background(.regularMaterial, in: Circle()) } }
        .privacySensitive()
    }

    private func details(_ detail: CatalogDetail, screen: CatalogBrowser.Screen, images: PersonalArtwork) -> some View {
        let title = detail.summary
        let action = catalogAction(kind: title.kind, available: title.available, audio: true, video: true)
        let playable = canPlay && detail.choices.contains { $0.playable } && (action == .video || action == .audio)
        return PageScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let key = title.poster {
                    BrowseArtwork(key: key, images: images)
                        .aspectRatio(2.0 / 3.0, contentMode: .fit)
                        .frame(maxWidth: .infinity, maxHeight: 260)
                }
                Text(title.title).font(.title2.bold())
                if let date = detail.publishedOn { Text(date).foregroundStyle(BrowsePalette.muted) }
                Button(action == .unsupported ? "Unsupported" : playable ? "Play or resume" : "Unavailable",
                       systemImage: "play.fill") {
                    Task { await browser.act(.play(replay: false), shown: screen.visit) }
                }.buttonStyle(.borderedProminent).disabled(!playable || screen.busy)
                if playable {
                    Button("Play from start") {
                        Task { await browser.act(.play(replay: true), shown: screen.visit) }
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

    var body: some View {
        let screen = browser.screen
        if let player = screen.playback, browser.current {
            CatalogPlayerScreen(player: player, title: screen.detail?.summary.title ?? "", phase: phase,
                back: { Task { await browser.act(.back, shown: screen.visit) } }, revoke: {
                    if browser.screen.playback === player { browser.revoke() }
                })
                .overlay { if phase != .active { Color.black.ignoresSafeArea() } }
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
