import SwiftUI
import FerrexDesign
import FerrexConnectFfi

/// The same normal-mode read backs the Collections tab and a member frame
/// reached from Home, saved navigation or native intake.
struct CollectionsRoot: View {
    let collection: BrowseID?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    var body: some View {
        if let store, let features = store.features, let session = features.session, let shell {
            let navigator = PhoneShellBrowseNavigator(shell: shell)
            Group {
                if collection == nil, features.canSaveCollections, features.builder.presented {
                    CollectionBuilder(model: features.builder, features: features, session: session,
                                      images: store.images, navigator: navigator)
                } else {
                    CollectionList(collection: collection, features: features, session: session, navigator: navigator)
                }
            }.id(session.generation)
        } else {
            UnavailableSurface(.collections)
        }
    }
}

// Let long status labels use the width of the icon at the largest sizes.
private struct MemberLabelStyle: LabelStyle {
    @Environment(\.dynamicTypeSize) private var type

    func makeBody(configuration: Configuration) -> some View {
        if type >= .accessibility3 {
            configuration.title
        } else {
            Label(configuration).labelStyle(.titleAndIcon)
        }
    }
}

private struct CollectionList: View {
    @Environment(BrowseStore.self) private var store: BrowseStore?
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
    @State private var saves: [CollectionSubmission] = []
    @State private var savesFailed = false
    @State private var refreshSaves = 0

    private var saveReports: [FerrexFeedback] {
        guard features.session == session, collection == nil, features.canSaveCollections else { return [] }
        if savesFailed {
            return [FerrexFeedback("Couldn’t load pending saves", kind: .warningToast, subject: String(refreshSaves),
                                   action: FerrexStatusAction("Retry") { refreshSaves &+= 1 })]
        }
        return saves.compactMap { $0.saveProblem }
    }

    var body: some View {
        Group {
            switch page {
            case .loading:
                if collection == nil, features.canSaveCollections {
                    List {
                        builderEntry
                        OutstandingSaves(features: features, saves: saves)
                        ProgressView("Loading collections…").listRowBackground(ShellPalette.bar)
                    }
                } else {
                    ProgressView("Loading collections…")
                }
            case .directory(let rows):
                List {
                    if features.canSaveCollections { builderEntry }
                    OutstandingSaves(features: features, saves: saves)
                    if rows.isEmpty {
                        ContentUnavailableView("No saved collections", systemImage: "square.stack",
                                               description: Text("Saved lists will appear here."))
                            .listRowBackground(ShellPalette.bar)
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
                .listBackToTop()
            case .members(let header, let rows):
                List {
                    Section {
                        if let collection {
                            MediaConnectionsButton(route: .collections(collection))
                                .connectionsPresentation(.collections(collection))
                        }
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
                            if let title = row.title, let target = row.catalog, let store {
                                Button {
                                    guard features.session == session, store.authority == session.scope.authority,
                                          session.scope.permits(target.library),
                                          navigator.shell.isCurrent(navigator.caller) else { return }
                                    store.selectedCatalogTitle = target
                                    navigator.shell.select(.libraries)
                                } label: {
                                    Label(title, systemImage: "play.rectangle")
                                }
                            } else if let title = row.title, let route = row.route {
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
                    } header: {
                        // A saved route can lack the title that normally appears in the shell.
                        if navigator.shell.title(of: navigator.shell.view.top) != header.title {
                            Text(header.title)
                        }
                    }
                    .labelStyle(MemberLabelStyle())
                    .listRowBackground(ShellPalette.bar)
                }
                .listBackToTop()
            case .missing:
                ContentUnavailableView("Collection unavailable", systemImage: "square.stack")
            case .failed:
                List {
                    if collection == nil, features.canSaveCollections {
                        builderEntry
                        OutstandingSaves(features: features, saves: saves)
                    }
                    ContentUnavailableView {
                        Label("Collections could not be loaded", systemImage: "square.stack")
                    } actions: {
                        Button("Retry") { revision &+= 1 }
                    }
                    .listRowBackground(ShellPalette.bar)
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background { FerrexGround() }
        .tint(ShellPalette.accent)
        .ferrexFeedback(saveReports)
        .task(id: [revision, refreshSaves]) {
            guard collection == nil, features.canSaveCollections else { return }
            savesFailed = false
            do {
                let pending = try await features.outstanding(in: session)
                if !Task.isCancelled, features.session == session { saves = pending }
            } catch {
                if !Task.isCancelled, features.session == session { savesFailed = true }
            }
        }
        .task(id: revision) { await load() }
        .onChange(of: features.collectionRevision) { revision &+= 1 }
        .onServerReturn {
            if case .failed = page { revision &+= 1 } else if savesFailed { refreshSaves &+= 1 }
        }
    }

    private var builderEntry: some View {
        let model = features.builder
        let resume = !model.saved && (model.building || model.page != nil || !model.trimmed.isEmpty)
        let label = model.building ? "View draft progress" : model.pendingSave ? "Check collection save"
            : resume ? "Resume draft" : "Build a collection"
        return Button {
            guard features.session == session else { return }
            if model.saved { model.reset() }
            model.presented = true
        } label: {
            HStack(spacing: 14) {
                Image(systemName: "sparkles")
                    .font(.title2).foregroundStyle(ShellPalette.accent)
                    .frame(width: 44, height: 44)
                    .background(ShellPalette.accent.opacity(0.13), in: Circle())
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 6) {
                    Text(label)
                        .font(.headline).foregroundStyle(ShellPalette.text)
                    Text(model.building ? model.progress.map { "\($0.state) · \($0.total)" } ?? "Preparing your draft…"
                         : resume ? model.trimmed : "Describe an idea, review the picks and save your favorites.")
                        .lineLimit(3).font(.subheadline).foregroundStyle(ShellPalette.muted)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").foregroundStyle(ShellPalette.muted)
            }.padding(.vertical, 12).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("open-collection-builder")
        .listRowBackground(ShellPalette.bar)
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
