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

    func permitsPoster(_ item: ItemKey) -> Bool {
        guard item.shellKeysAreValid, item.library.map({ session.scope.permits($0.lowercased()) }) ?? true else {
            return false
        }
        switch route {
        case .detail(let source): return source == item
        case .browse(.home), .browse(.libraries): return item.library != nil
        default: return false
        }
    }

    func posterIsCurrent(_ item: ItemKey) -> Bool {
        current && permitsPoster(item) && features.saveTarget == nil && features.connectionTrails[shell.view.top.id] == nil
    }

    func canSavePoster(_ item: ItemKey) -> Bool {
        features.canSaveCollections && (item.kind == .movie || item.kind == .series) && item.library != nil
    }

    func savePoster(_ item: ItemKey, title: String) {
        guard posterIsCurrent(item), canSavePoster(item) else { return }
        features.openSave(for: item, title: title)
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
    @Environment(\.dynamicTypeSize) private var type
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    let route: ShellRoute
    var cover: BrowseImageKey? = nil
    var backdrop: BrowseImageKey? = nil

    var body: some View {
        if let entry = ConnectionEntry(shell, store, route: route), MediaConnections.Node.origin(route) != nil {
            Button { entry.open(cover: cover, backdrop: backdrop) } label: {
                if case .collections = route {
                    HStack(spacing: 12) {
                        if type < .accessibility3 {
                            Image(systemName: "point.3.connected.trianglepath.dotted")
                                .font(.title3)
                                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                                .frame(width: 28)
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Connections").font(.headline)
                                .lineLimit(1).minimumScaleFactor(0.7)
                            Text("Shared credits and themes")
                                .font(.subheadline)
                                .foregroundStyle(ShellPalette.muted)
                        }
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right").font(.footnote)
                            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                    }
                    .foregroundStyle(ShellPalette.accent)
                    .padding(.vertical, 6)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                } else {
                    ViewThatFits(in: .horizontal) {
                        Label("Connections", systemImage: "point.3.connected.trianglepath.dotted")
                            .fixedSize(horizontal: true, vertical: false)
                        Image(systemName: "point.3.connected.trianglepath.dotted")
                    }
                    .font(.callout.weight(.semibold))
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
                }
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
        if let route, case .detail(let item) = route,
           let entry = ConnectionEntry(shell, store, route: route), entry.permitsPoster(item),
           MediaConnections.Node.origin(route) != nil {
            let explore: @MainActor () -> Void = { entry.open(cover: cover, backdrop: backdrop) }
            Button(action: explore) { content }
                .buttonStyle(.plain)
                .accessibilityLabel("Connections for \(title)")
                .modifier(PosterCommands(title: title, item: item, entry: entry, shape: .full,
                                         details: nil, admitted: { true }, explore: explore))
        } else {
            content
        }
    }
}

/// Rotate both faces about the same axis. The crossfade only runs edge-on,
/// so neither the art nor the back label ever reads backwards.
struct PosterFaces<Front: View, Back: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let turned: Bool
    var retainArtwork = false
    @ViewBuilder let front: () -> Front
    @ViewBuilder let back: () -> Back

    var body: some View {
        face(front(), hidden: turned, angle: turned ? 180 : 0, retain: retainArtwork)
            .overlay { face(back(), hidden: !turned, angle: turned ? 0 : -180) }
    }

    private func face<Face: View>(_ view: Face, hidden: Bool, angle: Double, retain: Bool = false) -> some View {
        // Keep the same loaded art and its caption throughout the turn.
        // Counter the mirror at the edge of the turn. Hide the front's actions.
        view.scaleEffect(x: retain && hidden ? -1 : 1, y: 1)
            .opacity(hidden && !retain ? 0 : 1)
            .animation(reduceMotion ? nil : .linear(duration: 0.02).delay(0.125), value: turned)
            .rotation3DEffect(.degrees(angle), axis: (x: 0, y: 1, z: 0), perspective: 0.4)
            .animation(reduceMotion ? nil : .easeInOut(duration: 0.27), value: turned)
            .allowsHitTesting(!hidden)
            .accessibilityHidden(hidden)
    }
}

/// The native front keeps its default activation and VoiceOver label. Touch
/// and accessibility shortcuts dispatch through the same admitted actions.
struct TurnablePoster: ViewModifier {
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    let title: String
    let target: BrowseDetailRoute?
    let route: ShellRoute
    let details: (@MainActor () -> Void)?
    var shape: PosterMenu.Shape = .portrait
    var cover: BrowseImageKey? = nil
    var backdrop: BrowseImageKey? = nil
    let admitted: @MainActor () -> Bool

    func body(content: Content) -> some View {
        if let target, let details, let entry = ConnectionEntry(shell, store, route: route),
           entry.permitsPoster(target.item) {
            content.modifier(PosterCommands(title: title, item: target.item, entry: entry, shape: shape,
                                            details: details, admitted: admitted,
                                            explore: { entry.open(target, cover: cover, backdrop: backdrop) }))
        } else {
            content
        }
    }
}

private struct PosterCommands: ViewModifier {
    @State private var turned = false
    @State private var selection: PosterAction?
    let title: String
    let item: ItemKey
    let entry: ConnectionEntry
    let shape: PosterMenu.Shape
    let details: (@MainActor () -> Void)?
    let admitted: @MainActor () -> Bool
    let explore: @MainActor () -> Void

    private var menu: PosterMenu {
        var rows: [PosterAction] = []
        if details != nil { rows.append(.details) }
        if entry.canSavePoster(item) { rows.append(.save) }
        rows.append(.connections)
        return PosterMenu(shape: shape, rows: rows)
    }

    private func current() -> Bool {
        entry.posterIsCurrent(item) && admitted()
    }

    private func perform(_ action: PosterAction) {
        guard current() else { return }
        switch action {
        case .details: details?()
        case .save: entry.savePoster(item, title: title)
        case .connections: explore()
        }
    }

    private func preview(_ open: Bool, _ row: PosterAction? = nil) {
        turned = open
        selection = row
    }

    func body(content: Content) -> some View {
        let actions = menu
        PosterFaces(turned: turned, retainArtwork: true) {
            content.accessibilityActions {
                if actions.rows.contains(.save) {
                    Button("Save to collection") { perform(.save) }
                }
                if details != nil {
                    Button("Connections") { perform(.connections) }
                }
            }
        } back: {
            ConnectionPosterBack(menu: actions, selected: selection, held: turned)
        }
        .overlay {
            PosterTouchSurface(menu: actions, current: current, preview: preview,
                               tap: details ?? explore, perform: perform)
                .accessibilityHidden(true)
                .id(item.media)
                .id(entry.session.generation)
        }
        .sensoryFeedback(.impact(weight: .light), trigger: turned) { _, next in next }
        .sensoryFeedback(.selection, trigger: selection) { _, next in next != nil }
        .onDisappear { preview(false) }
        .onChange(of: item) { _, _ in preview(false) }
        .onChange(of: entry.session.generation) { _, _ in preview(false) }
        .onChange(of: actions) { _, _ in preview(false) }
    }
}
