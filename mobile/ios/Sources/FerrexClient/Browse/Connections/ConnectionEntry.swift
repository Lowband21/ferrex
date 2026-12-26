import SwiftUI
import FerrexPresentationCore

/// A single presenter per navigation frame, including a Home rail with the
/// same title in several places. The opener checks the displayed occurrence
/// again when tapped. A stale card cannot start a read in a different frame.
@MainActor
struct ConnectionEntry {
    let shell: PhoneShellModel
    let caller: CallerToken
    let route: ShellRoute
    let features: LiveFeatureData
    let session: FeatureSession

    init?(_ shell: PhoneShellModel?, _ store: BrowseStore?, route: ShellRoute) {
        guard let shell, ShellRoute(shell.view) == route, shell.view.playback == nil,
              let features = store?.features, let session = features.session else { return nil }
        self.shell = shell
        caller = shell.view.caller
        self.route = route
        self.features = features
        self.session = session
    }

    var current: Bool {
        shell.isCurrent(caller) && ShellRoute(shell.view) == route && shell.view.playback == nil
            && features.session == session
    }

    func open(_ title: BrowseDetailRoute? = nil, cover: BrowseImageKey? = nil, backdrop: BrowseImageKey? = nil) {
        guard current, features.connectionTrails[shell.view.top.id] == nil else { return }
        let target: ShellRoute
        if let title {
            guard case .browse(let destination) = route, destination == .home || destination == .libraries,
                  session.scope.permits(title.library.value) else { return }
            target = .detail(title.item)
        } else {
            target = route
        }
        guard let origin = MediaConnections.Node.origin(target) else { return }
        // A season opens its series. Its artwork may belong to a single season.
        let keepArt: Bool
        if case let .detail(item) = target, item.kind == .season { keepArt = false } else { keepArt = true }
        let path = MediaConnections.Trail(origin: origin, cover: keepArt ? cover : nil,
                                          backdrop: keepArt ? backdrop : nil)
        features.connectionTrails.set(shell.view.top.id, path)
    }
}

private struct ConnectionPresentation: ViewModifier {
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    let route: ShellRoute

    func body(content: Content) -> some View {
        // Keep the same structural identity if the user signs in or the
        // currently presented sheet pushes Details.
        let entry = ConnectionEntry(shell, store, route: route)
        let trail = entry.flatMap { $0.features.connectionTrails[$0.shell.view.top.id] }
        let presented = Binding<MediaConnections.Trail?>(
            get: { entry?.current == true ? trail : nil },
            set: { next in
                guard next == nil, let entry, entry.current, let trail,
                      entry.features.connectionTrails[entry.shell.view.top.id] === trail else { return }
                entry.features.connectionTrails.remove(entry.shell.view.top.id)
            })
        content.sheet(item: presented) { path in
            if let store, let entry, entry.current {
                ConnectionsSheet(trail: path, features: entry.features, session: entry.session,
                                 shell: entry.shell, caller: entry.caller, images: store.images,
                                 close: { presented.wrappedValue = nil })
            }
        }
    }
}

extension View {
    func connectionsPresentation(_ route: ShellRoute) -> some View {
        modifier(ConnectionPresentation(route: route))
    }
}

extension DetailImageRef {
    var connectionBackdrop: BrowseImageKey? {
        guard let id = BrowseID(key), role == .backdrop || role == .still else { return nil }
        return BrowseImageKey(iid: id.value, category: role == .still ? .episode : .backdrop)
    }

    var connectionCover: BrowseImageKey? {
        guard let id = BrowseID(key), role == .poster || role == .still else { return nil }
        return BrowseImageKey(iid: id.value, category: role == .still ? .episode : .poster)
    }
}

/// Details and collection headers go directly to their own starting point.
struct MediaConnectionsButton: View {
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    let route: ShellRoute
    var cover: BrowseImageKey? = nil
    var backdrop: BrowseImageKey? = nil

    var body: some View {
        if let entry = ConnectionEntry(shell, store, route: route), MediaConnections.Node.origin(route) != nil {
            Button { entry.open(cover: cover, backdrop: backdrop) } label: {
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
        }
    }
}

struct DetailConnectionsArtwork: ViewModifier {
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    let route: ShellRoute?
    let title: String
    var cover: BrowseImageKey? = nil
    var backdrop: BrowseImageKey? = nil

    func body(content: Content) -> some View {
        if let route, let entry = ConnectionEntry(shell, store, route: route),
           MediaConnections.Node.origin(route) != nil {
            Button { entry.open(cover: cover, backdrop: backdrop) } label: {
                content.overlay(alignment: .bottomTrailing) {
                    ConnectionCorner(symbol: "point.3.connected.trianglepath.dotted")
                }
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Connections for \(title)")
        } else {
            content
        }
    }
}

private struct ConnectionCorner: View {
    let symbol: String

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 15, weight: .semibold))
            .foregroundStyle(ShellPalette.accent)
            .frame(width: 30, height: 30)
            .background(ShellPalette.canvas.opacity(0.92), in: Circle())
            .frame(width: 44, height: 44)
            .contentShape(Rectangle())
    }
}

/// Rotate both faces about the same axis. The crossfade only runs edge-on,
/// so neither the art nor the back label ever reads backwards.
struct PosterFaces<Front: View, Back: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let turned: Bool
    @ViewBuilder let front: () -> Front
    @ViewBuilder let back: () -> Back

    var body: some View {
        face(front(), hidden: turned, angle: turned ? 180 : 0)
            .overlay { face(back(), hidden: !turned, angle: turned ? 0 : -180) }
    }

    private func face<Face: View>(_ view: Face, hidden: Bool, angle: Double) -> some View {
        view.opacity(hidden ? 0 : 1)
            .animation(reduceMotion ? nil : .linear(duration: 0.02).delay(0.125), value: turned)
            .rotation3DEffect(.degrees(angle), axis: (x: 0, y: 1, z: 0), perspective: 0.4)
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.27), value: turned)
            .allowsHitTesting(!hidden)
            .accessibilityHidden(hidden)
    }
}

/// The existing Details or Resume button stays intact on the front. A
/// separate 44-point corner, outside the button, also works with VoiceOver.
struct TurnablePoster: ViewModifier {
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @State private var turned = false
    let title: String
    let target: BrowseDetailRoute?
    let route: ShellRoute
    var corner: Alignment = .topTrailing
    var cover: BrowseImageKey? = nil
    var backdrop: BrowseImageKey? = nil
    let admitted: @MainActor () -> Bool

    func body(content: Content) -> some View {
        if let target, let entry = ConnectionEntry(shell, store, route: route),
           entry.session.scope.permits(target.library.value), target.item.shellKeysAreValid {
            PosterFaces(turned: turned) {
                content
            } back: {
                Button {
                    turned = false
                    if admitted() { entry.open(target, cover: cover, backdrop: backdrop) }
                } label: {
                    VStack(spacing: 8) {
                        Image(systemName: "point.3.connected.trianglepath.dotted")
                            .font(.title2).foregroundStyle(ShellPalette.accent)
                        Text("Connections").font(.caption.weight(.semibold))
                            .foregroundStyle(ShellPalette.text)
                            .minimumScaleFactor(0.8)
                    }
                    .padding(.horizontal, 4)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(ConnectionStyle.wash, in: RoundedRectangle(cornerRadius: 10))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Connections for \(title)")
                .accessibilityAction(.escape) { turned = false }
            }
            .overlay(alignment: corner) {
                Button {
                    if turned || (entry.current && admitted()) { turned.toggle() }
                } label: {
                    ConnectionCorner(symbol: turned ? "xmark" : "point.3.connected.trianglepath.dotted")
                }
                .buttonStyle(.plain)
                .accessibilityLabel(turned ? "Show poster, \(title)" : "Turn over, \(title)")
                .accessibilityHint(turned ? "Return to details and play actions" : "Show Connections")
            }
            .onDisappear { turned = false }
            .onChange(of: target) { _, _ in turned = false }
            .onChange(of: entry.session.generation) { _, _ in turned = false }
        } else {
            content
        }
    }
}
