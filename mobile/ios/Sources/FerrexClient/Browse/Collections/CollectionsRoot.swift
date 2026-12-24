import SwiftUI
import FerrexConnectFfi

/// The same normal-mode read backs the Collections tab and a member frame
/// reached from Home, saved navigation or native intake.
struct CollectionsRoot: View {
    let collection: BrowseID?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    var body: some View {
        if let features = store?.features, let session = features.session, let shell {
            CollectionList(collection: collection, features: features, session: session,
                           navigator: PhoneShellBrowseNavigator(shell: shell))
                .id(session.generation)
        } else {
            UnavailableSurface(.collections)
        }
    }
}

private struct CollectionList: View {
    let collection: BrowseID?
    let features: LiveFeatureData
    let session: FeatureSession
    let navigator: PhoneShellBrowseNavigator

    private enum Page {
        case loading
        case directory([CollectionHeader])
        case members(CollectionHeader, [CollectionMemberRow])
        case missing
        case failed
    }

    @State private var page = Page.loading
    @State private var revision = 0

    var body: some View {
        Group {
            switch page {
            case .loading:
                ProgressView("Loading collections…")
            case .directory(let rows):
                List {
                    OutstandingSaves(features: features, session: session)
                    if rows.isEmpty {
                        ContentUnavailableView("No collections", systemImage: "square.stack")
                    }
                    ForEach(rows, id: \.id) { row in
                        Button {
                            guard let id = BrowseID(row.id), features.session == session else { return }
                            navigator.openCollection(id, title: row.title, caller: navigator.caller, leaving: nil)
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Label(row.title, systemImage: "square.stack")
                                if let value = row.visibility, let audience = ItemVisibility(rawValue: value), audience != .owner {
                                    Text(row.owned ? audience.name : "\(audience.name) · View only")
                                        .font(.caption).foregroundStyle(ShellPalette.muted)
                                }
                            }
                        }
                        .listRowBackground(ShellPalette.bar)
                    }
                }
            case .members(let header, let rows):
                List {
                    Section(header.title) {
                        if let value = header.visibility, let audience = ItemVisibility(rawValue: value) {
                            if header.owned, session.fullAccess {
                                VisibilityButton(features: features, session: session, item: .collection(header.id),
                                                 title: header.title, current: audience, changed: features.didSaveCollection)
                            } else if !header.owned {
                                Label("\(audience.name) · View only", systemImage: "person.2")
                                    .font(.callout).foregroundStyle(ShellPalette.muted)
                            }
                        }
                        if header.owned, features.canSaveCollections {
                            Button("Edit collection") {
                                guard features.session == session else { return }
                                features.saveTarget = CollectionSaveTarget(session: session, intent: .edit(header))
                            }
                        }
                        if rows.isEmpty { Text("This collection has no available titles.") }
                        ForEach(rows) { row in
                            if let title = row.title, let route = row.route {
                                Button {
                                    guard features.session == session else { return }
                                    navigator.openDetail(route, title: title, caller: navigator.caller, leaving: nil)
                                } label: {
                                    VStack(alignment: .leading) {
                                        Text(title)
                                        if let subtitle = row.subtitle {
                                            Text(subtitle).font(.caption).foregroundStyle(ShellPalette.muted)
                                        }
                                    }
                                }
                            } else {
                                Label("Unavailable title", systemImage: "minus.circle")
                                    .foregroundStyle(ShellPalette.muted)
                            }
                        }
                    }
                    .listRowBackground(ShellPalette.bar)
                }
            case .missing:
                ContentUnavailableView("Collection unavailable", systemImage: "square.stack")
            case .failed:
                ContentUnavailableView {
                    Label("Collections could not be loaded", systemImage: "square.stack")
                } actions: {
                    Button("Retry") { revision &+= 1 }
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(ShellPalette.canvas)
        .tint(ShellPalette.accent)
        .task(id: revision) { await load() }
        .onChange(of: features.collectionRevision) { revision &+= 1 }
    }

    private func load() async {
        page = .loading
        do {
            let loaded: Page
            if let collection {
                if let header = try await features.collection(collection, in: session) {
                    let members = try await features.members(of: header, in: session)
                    loaded = .members(header, members)
                } else {
                    loaded = .missing
                }
            } else {
                loaded = .directory(try await features.directory(in: session))
            }
            _ = try features.current(session)
            page = loaded
        } catch {
            if !Task.isCancelled, features.session == session { page = .failed }
        }
    }
}
