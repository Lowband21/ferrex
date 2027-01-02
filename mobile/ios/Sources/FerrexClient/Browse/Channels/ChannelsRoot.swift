import SwiftUI
import FerrexDesign
import FerrexConnectFfi
import FerrexFoundation

/// Private programme reads end with the login that authorized them.
struct ChannelsRoot: View {
    @Environment(\.scenePhase) private var phase
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(PhoneShellModel.self) private var shell: PhoneShellModel?

    var body: some View {
        if let features = store?.features, let session = features.session, let shell {
            if let tab = features.channelGuide.broadcast {
                BroadcastBrowser(service: BroadcastService(features: features, session: session),
                                 navigator: PhoneShellBrowseNavigator(shell: shell), initial: tab)
                    .id(session.generation)
            } else if session.fullAccess {
                ChannelList(features: features, session: session, navigator: PhoneShellBrowseNavigator(shell: shell), guideState: features.channelGuide)
                    .id(session.generation)
            } else {
                VStack {
                    if features.channelGuide.broadcastAccess != .hidden {
                        BroadcastLinks(guide: features.channelGuide).padding()
                    }
                    ContentUnavailableView("Sign in with a password for personal channels",
                                           systemImage: "person.badge.key")
                }
                .id(session.generation)
                .task(id: phase) {
                    if phase == .active {
                        await features.channelGuide.checkBroadcast(BroadcastService(features: features, session: session))
                    }
                }
                .onServerReturn {
                    Task { await features.channelGuide.checkBroadcast(BroadcastService(features: features, session: session)) }
                }
            }
        } else {
            UnavailableSurface(.channels)
        }
    }
}

enum GuideFilter: String, CaseIterable {
    case all = "All"
    case personal = "Personal"
    case finite = "Lineups"
    case archive = "Archived"

    func includes(_ card: ChannelCard, search: String, programme: String? = nil) -> Bool {
        guard card.archived == (self == .archive) else { return false }
        if self == .personal && card.kind != .personal { return false }
        if self == .finite && card.kind != .finite { return false }
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        return query.isEmpty || card.title.localizedCaseInsensitiveContains(query) ||
            (!card.archived && !card.unavailable && programme?.localizedCaseInsensitiveContains(query) == true)
    }
}

/// The shell may replace the destination while a detail or player is open.
/// Keep only local UI choices here. The next appearance re-reads the session.
@MainActor @Observable
final class ChannelGuideMemory {
    var broadcast: BroadcastTab?
    private(set) var broadcastAccess = Broadcast.Access.hidden
    @ObservationIgnored private var checkID = UUID()

    func checkBroadcast(_ service: BroadcastService) async {
        let id = UUID()
        checkID = id
        let access = await service.access()
        guard id == checkID, !Task.isCancelled, service.features.session == service.session,
              service.features.channelGuide === self, broadcast == nil else { return }
        setBroadcastAccess(access)
    }

    func setBroadcastAccess(_ access: Broadcast.Access) {
        checkID = UUID()
        broadcastAccess = access
        if access == .hidden || (broadcast == .guide && access != .live) { broadcast = nil }
    }

    var selectedID: String?
    var revision = 0
    var uncertainPlayback = false
    var filter = GuideFilter.all
    var search = ""
    var draft: ChannelEditorModel?
}

private struct ChannelList: View {
    let features: LiveFeatureData
    let session: FeatureSession
    let navigator: PhoneShellBrowseNavigator
    @Environment(\.scenePhase) private var phase
    @Environment(\.dynamicTypeSize) private var type
    @State private var directory: ChannelDirectory?
    @State private var art = ChannelGuideArt()
    @State private var titles: [String: String] = [:]
    @State private var selected: ChannelSelection?
    @State private var archive: ChannelCard?
    @Bindable var guideState: ChannelGuideMemory
    private var filter: GuideFilter {
        get { guideState.filter }
        nonmutating set { guideState.filter = newValue }
    }
    private var search: String {
        get { guideState.search }
        nonmutating set { guideState.search = newValue }
    }
    @State private var creator = false
    @State private var nextStarter: (UUID, Starter)?
    @State private var choosingFollow = false
    @State private var followedID: String?
    private var draft: ChannelEditorModel? {
        get { guideState.draft }
        nonmutating set { guideState.draft = newValue }
    }
    @State private var editing = false
    @State private var reading = false
    @State private var writing = false
    @State private var message: String?
    @State private var readNotice: String?
    @State private var readID = 0
    @State private var accessRefresh = 0
    @State private var visit = UUID()
    @State private var returnID: String?

    private var busy: Bool { reading || writing }

    var body: some View {
        Group {
            if let directory, let selected {
                ChannelBoard(features: features, directory: directory, selection: selected,
                             navigator: navigator, busy: busy, message: message ?? readNotice, back: back,
                             edit: { begin(.editing(selected)) }, refresh: { reload(selected.detail.card.id) })
                    .id(selected.detail.card.id)
            } else {
                guide
            }
        }
        .environment(art)
        .task(id: directory?.visit) { await art.bind(directory, features: features) }
        .background { FerrexGround() }
        .tint(GuideInk.accent)
        .task {
            visit = UUID()
            if !writing { await load(id: guideState.selectedID) }
        }
        .onDisappear { visit = UUID(); readID &+= 1; reading = false }
        .onChange(of: guideState.revision) { _, _ in
            if !editing && !writing { Task { await load(id: guideState.selectedID) } }
        }
        .onChange(of: phase) { _, next in
            if next == .active && !busy && !editing && !art.editing { reload(selected?.detail.card.id) }
        }
        .onServerReturn {
            accessRefresh &+= 1
            if directory == nil && message == nil { reload(guideState.selectedID) }
        }
        .confirmationDialog(archive?.archived == true ? "Restore channel?" : "Archive channel?",
                            isPresented: Binding(get: { archive != nil }, set: { if !$0 { archive = nil } }),
                            titleVisibility: .visible, presenting: archive) { card in
            Button(card.archived ? "Restore" : "Archive") { setArchive(card) }
        } message: { card in
            Text(card.archived ? "\(card.title) will return to your guide." : "You can restore \(card.title) from Archived.")
        }
        .sheet(isPresented: $creator, onDismiss: finishChoosing) { creationPanel }
        .sheet(isPresented: $choosingFollow, onDismiss: finishFollowing) {
            NavigationStack {
                ChannelPicker(purpose: .follow { id in
                    guard choosingFollow, features.session == session else { return }
                    followedID = id
                    choosingFollow = false
                }, features: features, session: session)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { choosingFollow = false }
                    }
                }
            }
            .tint(GuideInk.accent)
        }
        .sheet(isPresented: $editing, onDismiss: finishEditing) {
            if let draft, let directory, features.session == session {
                ChannelEditor(model: draft, features: features, directory: directory)
            }
        }
    }

    private var guide: some View {
        ScrollViewReader { proxy in
            PageScrollView(proxy) {
                LazyVStack(alignment: .leading, spacing: 16) {
                    if guideState.broadcastAccess != .hidden {
                        BroadcastLinks(guide: guideState)
                    }
                    if let directory {
                        heading(directory)
                        if let draft {
                            HStack {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text("Draft").font(.caption).foregroundStyle(GuideInk.accent)
                                    Text(draft.title.isEmpty ? "Untitled channel" : draft.title).font(.headline)
                                }
                                Spacer()
                                Button("Continue editing") { editing = true }
                            }
                            .padding(16).background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 12))
                        }
                        if directory.cards.isEmpty && draft == nil {
                            Text("Choose what plays together. Your place is saved when you leave.")
                                .foregroundStyle(GuideInk.quiet)
                            creationChoices(directory)
                        } else if !directory.cards.isEmpty {
                            rows(directory)
                        }
                    }
                }
                .padding(20)
                .frame(maxWidth: 800, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
            .overlay(alignment: .top) {
                if reading { ProgressView("Checking channels…").padding().background(.regularMaterial) }
            }
            .ferrexFeedback((message ?? readNotice).map { words in
                FerrexFeedback("Channels", words, kind: message == nil ? .warningToast : .alert, action: FerrexStatusAction("Refresh channels") {
                    if !busy { reload(nil) }
                })
            })
            .task(id: accessRefresh) {
                await guideState.checkBroadcast(BroadcastService(features: features, session: session))
            }
            .onChange(of: phase) { _, next in
                if next == .active { accessRefresh &+= 1 }
            }
            .refreshable {
                accessRefresh &+= 1
                if !busy { await load(id: nil) }
            }
            .task(id: directory?.visit) {
                guard let snapshot = directory else { return }
                let values = try? await features.currentChannelTitles(from: snapshot)
                guard !Task.isCancelled, features.session == session, directory?.visit == snapshot.visit else { return }
                titles = values ?? [:]
            }
            .onAppear {
                if let returnID { proxy.scrollTo(returnID, anchor: .center) }
            }
        }
    }

    @ViewBuilder private func heading(_ directory: ChannelDirectory) -> some View {
        if !directory.cards.isEmpty && draft == nil {
            ViewThatFits(in: .horizontal) {
                HStack {
                    guideTitle(directory).fixedSize(horizontal: true, vertical: false)
                    Spacer(minLength: 12)
                    newChannel.fixedSize(horizontal: true, vertical: false)
                }
                VStack(alignment: .leading, spacing: 12) {
                    guideTitle(directory)
                    newChannel
                }
            }
        } else {
            guideTitle(directory)
        }
        if directory.cards.count >= 4 || !search.isEmpty {
            HStack {
                Image(systemName: "magnifyingglass").accessibilityHidden(true)
                TextField("Find a channel or programme", text: $guideState.search,
                          prompt: Text(type.isAccessibilitySize ? "Search" : "Find a channel or programme")
                            .foregroundStyle(GuideInk.quiet))
                    .autocorrectionDisabled()
                if !search.isEmpty {
                    Button("Clear search", systemImage: "xmark.circle.fill") { search = "" }
                        .labelStyle(.iconOnly).frame(width: 44, height: 44)
                }
            }.padding(.horizontal, 12).frame(minHeight: 48)
                .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 12))
        }
        if directory.cards.count > 1 || directory.cards.contains(where: \.archived) || filter != .all {
            ChannelFilterLayout {
                ForEach(GuideFilter.allCases.filter { choice in
                    choice == .all || choice == filter || directory.cards.contains { choice.includes($0, search: "") }
                }, id: \.self) { choice in
                    Button { filter = choice } label: {
                        Text(choice.rawValue)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(choice == filter ? ShellPalette.canvas : GuideInk.quiet)
                            .padding(.horizontal, 15).frame(minHeight: 44)
                            .background(choice == filter ? GuideInk.accent : GuideInk.raised, in: Capsule())
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(choice == filter ? .isSelected : [])
                }
            }
        }
    }

    private func guideTitle(_ directory: ChannelDirectory) -> some View {
        Text(directory.cards.isEmpty ? "Make your first channel" : "Your channels")
            .font(.title2.bold()).accessibilityAddTraits(.isHeader)
    }

    private var newChannel: some View {
        Button("New channel", systemImage: "plus") { creator = true }
            .buttonStyle(BrowsePrimaryAction()).disabled(busy)
    }

    @ViewBuilder private func rows(_ directory: ChannelDirectory) -> some View {
        let matching = directory.cards.filter { card in
            filter.includes(card, search: search, programme: titles[card.id])
        }.sorted { lhs, rhs in
            lhs.id == directory.mode?.active && rhs.id != directory.mode?.active
        }
        if matching.isEmpty {
            if filter == .all && search.isEmpty && directory.cards.contains(where: \.archived) {
                Text("Your channels are archived. Restore one or make a new channel.")
                Button("View archived channels") { filter = .archive }
            } else {
                Text(filter == .archive ? "No archived channels match." : "No matching channels.")
                Button("Show all channels") { filter = .all; search = "" }
            }
        }
        ForEach(matching, id: \.id) { card in
            GuideRow(card: card, mode: directory.mode, visit: directory.visit, programme: titles[card.id], access: directory.access[card.id], open: { open(card, from: directory) }, archive: {
                if draft?.replacing?.id == card.id { message = "Finish editing this channel before archiving it." }
                else { archive = card }
            })
            .disabled(busy)
            .id(card.id)
            Divider().overlay(ShellPalette.line)
        }
    }

    private enum Starter {
        case channel(ChannelCreation)
        case follow

        var ink: Color {
            switch self {
            case .channel(.personal): Color(red: 0.45, green: 0.87, blue: 0.80)
            case .channel(.reruns): Color(red: 0.95, green: 0.71, blue: 0.54)
            case .channel(.manual): Color(red: 0.66, green: 0.73, blue: 1)
            case .channel(.collection): Color(red: 0.80, green: 0.71, blue: 1)
            case .follow: Color(red: 0.76, green: 0.86, blue: 0.57)
            }
        }
    }

    private var creationPanel: some View {
        NavigationStack {
            ScrollView {
                if let directory {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("How would you like to watch?").font(.headline)
                        creationChoices(directory)
                    }.padding(20)
                }
            }
            .background(ShellPalette.canvas)
            .ferrexPageTitle("New channel")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { creator = false } }
            }
        }
        .tint(GuideInk.accent)
    }

    @ViewBuilder private func creationChoices(_ directory: ChannelDirectory) -> some View {
        let support = directory.client.support()
        ForEach(ChannelCreation.options(support, reruns: directory.client.extras().reruns), id: \.self) { choice in
            starterButton(title: choice.label, explanation: choice.explanation(collections: support.collections),
                          symbol: choice.symbol, ink: Starter.channel(choice).ink) {
                selectStarter(.channel(choice), in: directory)
            }
        }
        if support.follow {
            starterButton(title: "Follow a series",
                          explanation: "Keep new episodes together in Following, using your regular watch progress.",
                          symbol: "plus.rectangle.on.rectangle", ink: Starter.follow.ink) { selectStarter(.follow, in: directory) }
        }
    }

    private func starterButton(title: String, explanation: String, symbol: String, ink: Color,
                               action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 14) {
                if !type.isAccessibilitySize {
                    Image(systemName: symbol).font(.title2).frame(width: 44, height: 44)
                        .background(ink.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(title).font(.headline)
                    Text(explanation).font(.subheadline).foregroundStyle(GuideInk.quiet)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right").font(.caption).accessibilityHidden(true)
            }
            .foregroundStyle(ink)
            .multilineTextAlignment(.leading).padding(16)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 12))
        }.disabled(busy || draft != nil)
    }

    private func selectStarter(_ pick: Starter, in snapshot: ChannelDirectory) {
        guard !busy, draft == nil, directory?.visit == snapshot.visit, features.session == session else { return }
        if creator {
            nextStarter = (snapshot.visit, pick)
            creator = false
        } else { openStarter(pick) }
    }

    private func finishChoosing() {
        guard let nextStarter else { return }
        self.nextStarter = nil
        guard nextStarter.0 == directory?.visit, features.session == session, !busy, draft == nil else { return }
        openStarter(nextStarter.1)
    }

    private func openStarter(_ pick: Starter) {
        switch pick {
        case .channel(let choice): begin(.new(choice))
        case .follow: choosingFollow = true
        }
    }

    private func finishFollowing() {
        let id = followedID
        followedID = nil
        if id != nil {
            filter = .all
            search = ""
        }
        reload(id)
    }

    private func begin(_ intent: ChannelEditorIntent) {
        guard let directory, !busy, features.session == session else { return }
        if case .editing(let item) = intent, !directory.canEdit(item.detail.card) { return }
        if let draft {
            guard case .editing(let item) = intent, draft.replacing?.id == item.detail.card.id else {
                message = "Continue or discard your draft in Channels before editing another channel."
                return
            }
        } else {
            draft = ChannelEditorModel(intent: intent, client: directory.client)
        }
        editing = true
    }

    private func finishEditing() {
        if let id = draft?.savedID {
            draft = nil
            filter = .all
            search = ""
            reload(id)
        } else if draft?.discarded == true || draft?.uncertain == true {
            let check = draft?.uncertain == true
            draft = nil
            if check { reload(nil) }
        }
    }

    private func back() {
        readID &+= 1
        reading = false
        selected = nil
        guideState.selectedID = nil
        message = nil
        readNotice = nil
    }

    private func reload(_ id: String?) {
        guard !busy else { return }
        let token = visit
        Task { @MainActor in
            guard token == visit, !busy else { return }
            await load(id: id)
        }
    }

    private func load(id: String?) async {
        readID &+= 1
        let token = readID
        message = nil
        readNotice = nil
        archive = nil
        reading = true
        defer { if token == readID { reading = false } }
        do {
            let result = try await features.channels(in: session)
            guard token == readID, features.session == session, !Task.isCancelled else { return }
            var detail: ChannelSelection?
            if let id, let card = result.cards.first(where: { $0.id == id && !$0.archived && !$0.unavailable }) {
                detail = try await features.channel(card, from: result)
            }
            guard token == readID, features.session == session, !Task.isCancelled else { return }
            titles = [:]
            directory = result
            selected = detail
            guideState.selectedID = detail?.detail.card.id
            returnID = detail?.detail.card.id
            if id != nil && detail == nil {
                readNotice = "The channel changed or is unavailable."
            } else if guideState.uncertainPlayback {
                readNotice = "Playback stopped before the last update was confirmed. Showing your saved position."
                guideState.uncertainPlayback = false
            }
        } catch {
            if token == readID, !Task.isCancelled {
                selected = nil
                directory = nil
                titles = [:]
                if case ChannelDeliveryError.changed = error {
                    readNotice = "The play order changed. Refresh for the latest programme."
                } else {
                    readNotice = "Channels couldn’t be refreshed. Check your connection and try again."
                }
            }
        }
    }

    private func open(_ card: ChannelCard, from directory: ChannelDirectory) {
        guard !busy, features.session == session, !card.archived, !card.unavailable else { return }
        readID &+= 1
        let token = readID
        reading = true
        message = nil
        readNotice = nil
        Task { @MainActor in
            defer { if token == readID { reading = false } }
            let answer = try? await features.channel(card, from: directory)
            guard token == readID, features.session == session else { return }
            selected = answer
            guideState.selectedID = answer?.detail.card.id
            returnID = card.id
            if answer == nil { message = "The channel changed or is unavailable. Refresh to check." }
        }
    }

    private func setArchive(_ card: ChannelCard) {
        guard let directory, features.session == session, !busy else { return }
        writing = true
        archive = nil
        Task { @MainActor in
            defer { writing = false }
            do {
                _ = try await features.archiveChannel(card, from: directory)
                if card.archived { filter = .all; search = "" }
                await load(id: nil)
            } catch {
                if features.session == session {
                    self.directory = nil
                    message = "The archive change couldn’t be confirmed. Refresh to check its current state."
                }
            }
        }
    }
}
