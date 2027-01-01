import SwiftUI
import FerrexPresentationCore

/// The Home, Libraries (Browse) and Search roots.
///
/// Browse reads a `BrowseStore` from the environment: the composition
/// (`ClientAppModel`) creates it over the composition's `LibraryCatalog`,
/// `BrowseImageSource` and friends, binds it to the session's ready authority
/// and injects it. The live composition has no catalog until the client data
/// layer exists (slice 8, after U4's DTO decision), so no store is injected and
/// each root shows the explicit unavailable state; only the development
/// composition, launched explicitly, shows its fixture library. Selections hand
/// off to detail pages through `PhoneShellModel` (read from the environment)
/// as typed `BrowseDetailRoute`s.
struct BrowseRoot: View {
    let destination: NavDestination
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    var body: some View {
        if let store, let shell {
            let navigator = PhoneShellBrowseNavigator(shell: shell)
            Group {
            switch destination {
            case .home:
                if let home = store.home {
                    HomeScreen(store: store, model: home, navigator: navigator)
                } else {
                    UnavailableSurface(destination)
                }
            case .libraries:
                LibraryScreen(store: store, navigator: navigator)
            case .search:
                if let search = store.search {
                    MediaSearchScreen(store: store, model: search, navigator: navigator)
                } else {
                    UnavailableSurface(destination)
                }
            default:
                UnavailableSurface(destination)
            }
            }
            .safeAreaInset(edge: .bottom) { MusicDock(store: store) }
        } else {
            UnavailableSurface(destination)
        }
    }
}

/// System controls and the compact bar use exactly the same listening owner.
private struct MusicDock: View {
    let store: BrowseStore
    @Environment(\.scenePhase) private var phase

    var body: some View {
        Group {
            if let browser = store.listening, browser.current {
                if let player = browser.screen.playback, player.listening {
                    HStack(spacing: 16) {
                        Button {
                            store.showingMusic = true
                        } label: {
                            VStack(alignment: .leading) {
                                Text(browser.screen.detail?.summary.title ?? "Now playing")
                                    .font(.headline).lineLimit(1)
                                if let artists = browser.screen.detail?.media?.artists, !artists.isEmpty {
                                    Text(artists.joined(separator: " · ")).font(.caption).lineLimit(1)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading)
                        }
                        Button(player.playing ? "Pause" : "Play", systemImage: player.playing ? "pause.fill" : "play.fill") {
                            player.playing ? player.pause() : player.play()
                        }.labelStyle(.iconOnly).disabled(!player.ready || player.leaving || player.writer.uncertain)
                        Button("Stop", systemImage: "stop.fill") {
                            Task { if await player.finish() { store.stopListening(browser) } }
                        }.labelStyle(.iconOnly)
                    }
                    .padding(.horizontal).padding(.vertical, 10).background(.regularMaterial)
                } else if browser.screen.busy {
                    ProgressView("Loading next track…").padding(8)
                } else if let notice = browser.screen.notice {
                    HStack {
                        Text(notice)
                        Button("Dismiss") { store.stopListening(browser) }
                    }.padding(8)
                }
            }
        }
        .fullScreenCover(isPresented: Binding(
            get: { store.showingMusic && store.listening?.current == true },
            set: { if !$0 { store.showingMusic = false } }
        )) {
            if let browser = store.listening {
                Group {
                    if browser.screen.playback != nil {
                        PersonalPlayback(browser: browser, phase: phase, minimize: { store.showingMusic = false })
                    } else {
                        VStack(spacing: 18) {
                            if let notice = browser.screen.notice { Text(notice) }
                            else { ProgressView("Loading next track…") }
                            Button("Stop") { store.stopListening(browser) }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .interactiveDismissDisabled()
                    }
                }.restartNotice()
            }
        }
    }
}
