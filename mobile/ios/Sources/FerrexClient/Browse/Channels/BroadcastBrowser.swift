import SwiftUI
import FerrexDesign
import FerrexFoundation

enum BroadcastTab: String, CaseIterable {
    case guide = "Live TV"
    case recordings = "Recordings"
    case rules = "Rules"

    static func available(_ access: Broadcast.Access) -> [Self] {
        switch access {
        case .hidden: []
        case .recordings: [.recordings, .rules]
        case .live: allCases
        }
    }
}

/// A menu picker adds an inset and a second chevron to its selected text.
/// Give the section title the space between the two 44-point tap targets.
struct BroadcastTabMenu: View {
    @Binding var tab: BroadcastTab
    var choices = BroadcastTab.allCases

    var body: some View {
        Menu {
            Picker("Television", selection: $tab) {
                ForEach(choices, id: \.self) { Text($0.rawValue) }
            }.pickerStyle(.inline)
        } label: {
            HStack(spacing: 4) {
                Text(tab.rawValue)
                    .font(.callout.weight(.semibold))
                    .lineLimit(1)
                    .minimumScaleFactor(0.55)
                Image(systemName: "chevron.down")
                    .font(.caption.bold())
                    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                    .accessibilityHidden(true)
            }
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .foregroundStyle(GuideInk.accent)
        .accessibilityLabel("Television, \(tab.rawValue)")
    }
}

struct BroadcastLinks: View {
    let guide: ChannelGuideMemory
    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 10) { links }.fixedSize(horizontal: true, vertical: false)
            VStack(alignment: .leading) { links }
        }
        .buttonStyle(.bordered)
        .tint(GuideInk.accent)
    }
    @ViewBuilder private var links: some View {
        if guide.broadcastAccess == .live {
            Button { guide.broadcast = .guide } label: { Label("Live TV", systemImage: "antenna.radiowaves.left.and.right") }
        }
        if guide.broadcastAccess != .hidden {
            Button { guide.broadcast = .recordings } label: { Label("Recordings", systemImage: "record.circle") }
        }
    }
}

private struct BroadcastSelection: Identifiable {
    var channel: Broadcast.Station
    var airing: Broadcast.Airing?
    var id: String { airing?.id ?? channel.id }
}

private enum RecordingGroup: String, CaseIterable {
    case saved = "Watch"
    case upcoming = "Schedule"
    case issues = "Needs attention"
    case trash = "Trash"
    case all = "All activity"

    func includes(_ row: Broadcast.Recording) -> Bool {
        switch self {
        case .all: row.status != "deleted"
        case .upcoming: row.pending || row.active
        case .saved: row.playable
        case .issues where row.shared == true: false
        case .issues: (row.problem != nil && !["deleted", "cancelled"].contains(row.status)) || ["conflict", "partial", "failed"].contains(row.status)
        case .trash: row.status == "deleted" && row.recover_until != nil
        }
    }
}

/// The guide timer keeps its backoff even when it has nothing to report.
/// A failed poll cannot replace a foreground error or acknowledge a write.
@MainActor
struct BroadcastRefresh {
    private(set) var failed = false
    private(set) var issue: String?

    mutating func finish(_ error: Error?, automatic: Bool) {
        failed = error != nil
        guard let error else { issue = nil; return }
        if automatic {
            switch error as? NativeRequestError {
            case .http(401), .http(403), .http(404): break
            default: return
            }
        }
        issue = BroadcastBrowser.problem(error)
    }
}

struct BroadcastBrowser: View {
    let service: BroadcastService
    let navigator: PhoneShellBrowseNavigator
    @Environment(\.scenePhase) private var phase
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var tab: BroadcastTab
    @State private var filter = Broadcast.Filter()
    @State private var search = ""
    @State private var guide: Broadcast.Guide?
    @State private var lineup = Broadcast.Filter()
    @State private var recorder: Broadcast.Recorder?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @State private var group = RecordingGroup.saved
    @State private var detailID: String?
    @State private var review: String?
    @State private var previousStation: Broadcast.Station?
    @State private var opening: String?
    @State private var wide = false
    @State private var restore: String?
    @FocusState private var searching: Bool
    private var canEdit: Bool { service.session.fullAccess && guide?.read_only != true && recorder?.read_only != true }
    private var singleBar: Bool { typeSize.isAccessibilitySize || (wide && typeSize <= .xLarge) }
    private var grid: Bool { wide && typeSize <= .xLarge && filter.search.isEmpty }
    private var root: Bool { selection == nil && detailID == nil }
    private var backTitle: String {
        if detailID != nil { return selection == nil ? "Recordings" : "Programme" }
        if previousStation != nil { return "Schedule" }
        return selection == nil ? "Channels" : "Guide"
    }
    @State private var category = ""
    @State private var selection: BroadcastSelection?
    @State private var draft: Broadcast.Draft?
    @State private var playing: Broadcast.Tune?
    @State private var confirm: Confirmation?
    @State private var notice: String?
    @State private var issue: String?
    @State private var refresh = BroadcastRefresh()
    @State private var reading = false
    @State private var writing = false
    @State private var generation = UUID()

    init(service: BroadcastService, navigator: PhoneShellBrowseNavigator, initial: BroadcastTab) {
        self.service = service
        self.navigator = navigator
        _tab = State(initialValue: initial)
    }

    private struct Confirmation: Identifiable {
        let id = UUID()
        let title, explanation, action: String
        let destructive: Bool
        let command: Broadcast.Command
    }

    var body: some View {
        VStack(spacing: 6) {
            navigation
            if root && !singleBar {
                tabs.pickerStyle(.segmented).padding(.horizontal)
            }
            ScrollViewReader { proxy in
                PageScrollView(proxy) {
                    LazyVStack(alignment: .leading, spacing: 14, pinnedViews: [.sectionHeaders]) {
                        Color.clear.frame(height: 1).id("broadcast-top")
                        if !canEdit {
                            Text("Sign in with a password to change favourites or recordings.")
                                .font(.callout).foregroundStyle(GuideInk.quiet)
                        }
                        if let detailID {
                            if let recorder, let recording = recorder.recordings.first(where: { $0.id == detailID }) {
                                recordingDetail(recording, schedule: recorder).controlSize(.large)
                            } else { Text("This recording is no longer available. Refresh to check your library.") }
                        } else if let selection { programme(selection) }
                        else if tab == .guide { guideContent }
                        else if let recorder {
                            if tab == .recordings { library(recorder) }
                            else { rules(recorder) }
                        } else if !reading && guide?.hasRecorder == false {
                            Text("No recording libraries are available to this account.")
                                .foregroundStyle(GuideInk.quiet)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal).padding(.bottom, 32)
                }
                .onChange(of: tab) { _, value in
                    guard service.features.session == service.session, service.features.channelGuide.broadcast != nil,
                          choices.contains(value) else { return }
                    service.features.channelGuide.broadcast = value
                    proxy.scrollTo("broadcast-top", anchor: .top)
                }
                .onChange(of: selection?.id) { _, _ in returnToRow(proxy) }
                .onChange(of: detailID) { _, _ in returnToRow(proxy) }
                .onChange(of: filter) { _, _ in proxy.scrollTo("broadcast-top", anchor: .top) }
            }
        }
        .tint(GuideInk.accent)
        .background { FerrexGround() }
        .onGeometryChange(for: Bool.self) { $0.size.width >= 740 } action: { wide = $0 }
        .ferrexFeedback(feedback)
        .onDisappear { opening = nil }
        .task(id: filter) {
            await load()
            while !Task.isCancelled {
                let interval = guide?.initializing == true && !refresh.failed ? 3 : (tab == .guide ? 45 : 10)
                do { try await Task.sleep(for: .seconds(interval)) } catch { return }
                if phase == .active && playing == nil && draft == nil && !writing && !reading { await load(silent: true) }
            }
        }
        .onChange(of: phase) { _, next in
            if next == .active && playing == nil && draft == nil && !writing && !reading { Task { await load(silent: true) } }
        }
        .onChange(of: tab) { _, _ in
            clearFeedback()
            if !reading && !writing { Task { await load() } }
        }
        .sheet(item: $draft) { value in
            BroadcastEditor(draft: value, destinations: recorder?.destinations ?? []) { command in
                try await write(command)
                draft = nil
            }
        }
        .fullScreenCover(item: $playing, onDismiss: { Task { await load(silent: true) } }) { tune in
            BroadcastPlayer(service: service, initial: tune, guide: guide, filter: lineup) { page, updated in
                selection = nil
                filter = page
                lineup = page
                guide = updated
            }
            .restartNotice()
        }
        .confirmationDialog(confirm?.title ?? "", isPresented: Binding(
            get: { confirm != nil }, set: { if !$0 { confirm = nil } }
        ), titleVisibility: .visible, presenting: confirm) { item in
            Button(item.action, role: item.destructive ? .destructive : nil) { submit(item.command) }
        } message: { item in Text(item.explanation) }
    }

    private var choices: [BroadcastTab] {
        BroadcastTab.available(guide?.access ?? service.features.channelGuide.broadcastAccess)
    }

    private var tabs: some View {
        Picker("Television", selection: $tab) {
            ForEach(choices, id: \.self) { Text($0.rawValue) }
        }
    }

    private func returnToRow(_ proxy: ScrollViewProxy) {
        guard root, let restore else {
            proxy.scrollTo("broadcast-top", anchor: .top)
            return
        }
        proxy.scrollTo(restore, anchor: .center)
        self.restore = nil
    }

    private func clearFeedback() {
        opening = nil
        notice = nil
        review = nil
        issue = nil
    }

    private func back() {
        clearFeedback()
        if detailID != nil { detailID = nil }
        else if let previousStation {
            selection = BroadcastSelection(channel: previousStation)
            self.previousStation = nil
        } else if selection != nil { selection = nil }
        else {
            generation = UUID()
            service.features.channelGuide.broadcast = nil
        }
    }

    private func inspect(_ id: String) {
        if root { restore = id }
        clearFeedback()
        detailID = id
    }

    private func showings(_ title: String) {
        let week = filter.showings(of: title)
        clearFeedback()
        detailID = nil
        selection = nil
        previousStation = nil
        restore = nil
        search = week.search
        filter = week
        tab = .guide
    }

    private var feedback: [FerrexFeedback] {
        var reports: [FerrexFeedback] = []
        if let issue {
            reports.append(FerrexFeedback("Live TV", issue, onDismiss: { self.issue = nil }))
        }
        if let problem = refresh.issue {
            reports.append(FerrexFeedback("Live TV", problem, kind: .warningToast,
                                          action: FerrexStatusAction("Refresh") { Task { await load() } }))
        }
        if let notice {
            if let review {
                reports.append(FerrexFeedback("Recording", notice, kind: .warningToast, subject: review,
                                              action: FerrexStatusAction("Review") { inspect(review) }))
            } else { reports.append(FerrexFeedback(notice, kind: .toast)) }
        }
        return reports
    }

    private func load(silent: Bool = false) async {
        guard !writing, !silent || !reading else { return }
        let id = UUID()
        generation = id
        if !silent { reading = true; refresh = BroadcastRefresh() }
        defer { if generation == id { reading = false } }
        do {
            let request = filter
            let view = try await service.guide(request)
            guard generation == id, !Task.isCancelled, service.features.session == service.session else { return }
            service.features.channelGuide.setBroadcastAccess(view.access)
            guide = view
            lineup = request
            guard view.hasRecorder else { recorder = nil; return }
            if view.access != .live {
                selection = nil
                previousStation = nil
                if tab == .guide { return }
            }
            let schedule = try await service.recordings()
            guard generation == id else { return }
            recorder = schedule
            refresh.finish(nil, automatic: silent)
        } catch {
            guard generation == id, !Task.isCancelled, service.features.session == service.session else { return }
            switch error as? NativeRequestError {
            case .http(401), .http(403), .http(404):
                service.features.channelGuide.setBroadcastAccess(.hidden)
                return
            default: break
            }
            refresh.finish(error, automatic: silent)
        }
    }

    static func problem(_ error: Error) -> String {
        switch error as? NativeRequestError {
        case .http(401): "Sign in again to use Live TV."
        case .http(410): "The live session ended. Open the channel again to continue."
        case .http(404), .http(503): "Live TV is unavailable. Check the server’s source and storage settings."
        case .http(403): "This account does not have access to that source or action."
        case .http(409): "No tuner is available or the schedule has changed. Refresh and check Recordings."
        case .http(400), .http(422): "Check the guide time, recording options and destination, then try again."
        default: "Couldn’t reach Live TV. Check the connection and refresh."
        }
    }

    private func write(_ command: Broadcast.Command) async throws {
        guard !writing else { throw NativeRequestError.stale }
        generation = UUID()
        reading = false
        writing = true
        notice = nil
        review = nil
        defer { writing = false }
        let result = try await service.recordings(command)
        recorder = result
        issue = nil
        if command.op == "preference" {
            let request = filter
            let view = try await service.guide(request)
            guide = view
            lineup = request
            if let selected = selection {
                if let row = view.channels.first(where: { $0.id == selected.channel.id }) {
                    selection?.channel = row
                } else { selection = nil }
            }
        }
        switch command.op {
        case "schedule", "revise", "retry":
            let receipt = result.receipt
            notice = receipt.text
            review = receipt.review
        case "protect":
            notice = command.protected == true ? "Protected from automatic cleanup." : "Automatic retention applies again."
        case "retain": notice = "Added to library. Watch history is unchanged."
        case "delete", "restore":
            detailID = nil
            restore = nil
            if command.op == "restore" { group = .saved }
            notice = command.op == "restore" ? "Recording restored." : "Moved to Trash. Restore it there before expiry."
        case "cancel": notice = "Recording updated."
        case "record_instead": notice = "Scheduled. Only the other airing was skipped."
        default: notice = nil
        }
    }

    private func submit(_ command: Broadcast.Command) {
        guard !writing else { return }
        Task {
            do { try await write(command) }
            catch NativeRequestError.http(409) where command.choice != nil {
                issue = "The schedule changed or another booking needs that tuner. Nothing was skipped. Refresh to review."
            }
            catch { issue = Self.problem(error) }
        }
    }

    private func warning(_ text: String) -> some View {
        Label(text, systemImage: "exclamationmark.triangle")
            .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
    }

    private func time(_ epoch: Int, day: Bool = true) -> String {
        broadcastTime(epoch, day: day)
    }

    private func bytes(_ value: Int) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(value), countStyle: .file)
    }


    private var navigation: some View {
        HStack(spacing: 6) {
            Button { back() } label: {
                if typeSize.isAccessibilitySize {
                    Image(systemName: "chevron.left").frame(width: 44, height: 44)
                } else {
                    Label(backTitle, systemImage: "chevron.left").frame(minHeight: 44)
                }
            }
            .accessibilityLabel("Back to \(backTitle)")
            Spacer(minLength: 0)
            if root && singleBar {
                if typeSize.isAccessibilitySize {
                    BroadcastTabMenu(tab: $tab, choices: choices).layoutPriority(1)
                } else {
                    tabs.pickerStyle(.segmented).frame(maxWidth: 380)
                }
                Spacer(minLength: 0)
            }
            Button { Task { await load() } } label: {
                ZStack {
                    if writing || reading || opening != nil { ProgressView() }
                    else { Image(systemName: "arrow.clockwise") }
                }.frame(minWidth: 44, minHeight: 44)
            }
            .disabled(reading || writing).accessibilityLabel("Refresh")
        }
        .padding(.horizontal)
    }

    private var searchField: some View {
        HStack(spacing: 0) {
            Button(action: find) {
                Image(systemName: "magnifyingglass").frame(minWidth: 44, minHeight: 44)
            }.accessibilityLabel("Search the guide")
            TextField("Search", text: $search,
                      prompt: Text(typeSize.isAccessibilitySize ? "Search" : "Channel or programme").foregroundColor(GuideInk.quiet))
                .focused($searching).submitLabel(.search).onSubmit(find)
                .accessibilityLabel("Channel or programme")
                .padding(.trailing, search.isEmpty ? 10 : 0)
            if !search.isEmpty || !filter.search.isEmpty {
                Button { search = ""; find() } label: {
                    Image(systemName: "xmark.circle.fill").frame(minWidth: 44, minHeight: 44)
                }.accessibilityLabel("Clear search")
            }
        }
        .frame(minHeight: 44)
        .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 12))
    }

    private var tools: some View {
        HStack(spacing: 4) {
            searchField
            Button {
                filter.favourites.toggle()
                filter.offset = 0
            } label: {
                Image(systemName: filter.favourites ? "star.fill" : "star")
                    .frame(minWidth: 44, minHeight: 44)
            }
            .accessibilityLabel("Favourites only")
            .accessibilityAddTraits(filter.favourites ? .isSelected : [])
            Menu {
                Toggle("Include hidden", isOn: Binding(get: { filter.hidden }, set: {
                    filter.hidden = $0
                    filter.offset = 0
                }))
                Button("Reset guide") { search = ""; filter = Broadcast.Filter() }
            } label: {
                Image(systemName: filter.hidden ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                    .frame(minWidth: 44, minHeight: 44)
            }.accessibilityLabel("Filter")
        }
    }

    @ViewBuilder private var guideContent: some View {
        let layout = grid ? AnyLayout(HStackLayout(spacing: 18)) : AnyLayout(VStackLayout(spacing: 6))
        layout {
            tools
            if let guide, filter.search.isEmpty && !guide.sources.isEmpty {
                BroadcastClock(guide: guide, anchor: guide.anchor(fixed: filter.start != nil),
                               fixed: filter.start != nil, move: move) {
                    if filter.start == nil { Task { await load() } }
                    else { filter.start = nil }
                }
                .frame(maxWidth: grid ? 348 : .infinity)
            }
        }
        if let guide {
            let anchor = guide.anchor(fixed: filter.start != nil)
            if !filter.search.isEmpty {
                Text("Matches through \(time(guide.end))").font(.callout).foregroundStyle(GuideInk.quiet)
            }
            ForEach(guide.sources) { source in
                if let problem = source.problem {
                    warning(source.name + " · " + problem)
                } else if let limit = source.streams, limit <= source.in_use {
                    Text("\(source.name) · \(source.usage(loading: guide.initializing == true))")
                        .font(.caption).foregroundStyle(GuideInk.quiet)
                }
            }
            if guide.channels.isEmpty && guide.initializing == true {
                ProgressView("Loading channels and programmes…")
            } else if guide.channels.isEmpty && filter.offset == 0 {
                if guide.sources.isEmpty && guide.hasRecorder {
                    Text("No live sources available. Open Recordings to see saved programmes.")
                } else {
                    Text(guide.sources.isEmpty ? "No live sources available to this account." : "No matches in this guide window.")
                }
            }
            let planned = recorder?.byAiring ?? [:]
            Section {
                ForEach(guide.channels) { row in
                    let source = guide.sources.first { $0.id == row.source }
                    BroadcastStationRow(station: row, anchor: filter.search.isEmpty ? anchor : guide.start, now: guide.now,
                                        grid: grid, fixed: filter.start != nil, search: !filter.search.isEmpty,
                                        canRecord: source?.can_record == true && canEdit, planned: planned,
                                        choose: { airing in
                                            clearFeedback()
                                            restore = row.id
                                            selection = BroadcastSelection(channel: row, airing: airing)
                                        }, watch: { watch(row) }, timer: { start in
                                            restore = row.id
                                            plan(row, "timer", at: start)
                                        }, favourite: favourite(row))
                    .id(row.id)
                }
            } header: {
                if grid && !guide.channels.isEmpty { BroadcastRuler(anchor: anchor, now: guide.now) }
            }
            if filter.offset > 0 || guide.total > guide.channels.count {
                HStack {
                    Button("Previous") { filter.offset = max(filter.offset - Broadcast.Filter.pageSize, 0) }.disabled(filter.offset == 0)
                    Spacer()
                    if guide.channels.isEmpty {
                        Text("End of guide").font(.caption)
                    } else {
                        Text("\(filter.offset + 1)–\(filter.offset + guide.channels.count) of \(guide.total)").font(.caption)
                    }
                    Spacer()
                    Button("Next") { filter.offset += Broadcast.Filter.pageSize }.disabled(filter.offset + Broadcast.Filter.pageSize >= guide.total)
                }
            }
        }
    }

    private func find() {
        searching = false
        clearFeedback()
        filter.search = filter.showings(of: search).search
        filter.start = nil
        filter.offset = 0
    }

    private func move(_ start: Int) {
        clearFeedback()
        filter.start = start
    }

    private func favourite(_ row: Broadcast.Station) -> (() -> Void)? {
        guard canEdit else { return nil }
        return {
            var preference = row.preference
            preference.favourite.toggle()
            submit(.init(op: "preference", channel: row.id, preference: preference))
        }
    }

    private func watch(_ station: Broadcast.Station) {
        playing = .init(channel: station.id, title: station.label)
    }

    @ViewBuilder private func programme(_ selected: BroadcastSelection) -> some View {
        let station = selected.channel
        let source = guide?.sources.first { $0.id == station.source }
        if let airing = selected.airing {
            programmeDetail(airing, station: station, source: source)
        } else {
            HStack(alignment: .center, spacing: 14) {
                if !typeSize.isAccessibilitySize { ChannelMark(title: station.name).frame(width: 90) }
                VStack(alignment: .leading, spacing: 4) {
                    Text(station.label).font(.title2.bold())
                    if let source {
                        Text(source.name + " · " + source.usage(loading: guide?.initializing == true))
                            .font(.callout).foregroundStyle(GuideInk.quiet)
                    }
                }
            }
            stationActions(station, source: source)
            let planned = recorder?.byAiring ?? [:]
            if station.programmes.isEmpty {
                Text("No listings for this time. You can still watch this channel.").foregroundStyle(GuideInk.quiet)
            } else {
                Text("Channel schedule").font(.headline)
                ForEach(station.programmes) { airing in
                    Button {
                        clearFeedback()
                        previousStation = station
                        selection = BroadcastSelection(channel: station, airing: airing)
                    } label: {
                        BroadcastListing(airing: airing, now: guide?.now ?? 0, match: planned[airing.id])
                    }.buttonStyle(.plain)
                }
            }
        }
    }

    @ViewBuilder private func programmeDetail(_ airing: Broadcast.Airing, station: Broadcast.Station, source: Broadcast.Source?) -> some View {
        let now = guide?.now ?? 0
        let current = airing.start <= now && now < airing.end
        let canRecord = source?.can_record == true && canEdit
        let match = recorder?.byAiring[airing.id]
        let booked = recorder?.rules.contains(where: { $0.id == match?.rule && $0.schedule.kind == "series" }) == true
        let live = airing.end_inferred == true ? "On now" : "On now · \((airing.end - now + 59) / 60) min left"
        let moment = current ? live : (airing.end <= now ? "Ended" : "Upcoming")
        BroadcastHeading(airing: airing, station: station.label, moment: moment, wide: grid)
        if airing.end_inferred == true {
            Text("The guide has no end time. Ferrex uses the next listing as an estimate. Use a timer to choose a different end.")
                .font(.callout).foregroundStyle(GuideInk.quiet)
        }
        if let problem = match?.problem { warning(problem) }
        VStack(alignment: .leading, spacing: 10) {
            if let match, match.active {
                Button { playing = .init(recording: match.id, title: match.label) } label: {
                    Label("Watch from beginning", systemImage: "play.fill")
                }.buttonStyle(.ferrexFilled).tint(.ferrex(.playAction))
            }
            if current {
                Button { watch(station) } label: { Label("Watch live", systemImage: "play.fill") }
                    .buttonStyle(.ferrexFilled).tint(.ferrex(.playAction))
            }
            if let match {
                Button { inspect(match.id) } label: {
                    if match.status == "conflict" { Label("Resolve conflict", systemImage: "exclamationmark.triangle") }
                    else { Label("\(match.guideStatus) · Options", systemImage: "record.circle") }
                }
                if match.status == "recording" && canRecord { stopButton(match) }
            } else if airing.end <= now {
                Button("Find another showing") { showings(airing.title) }.buttonStyle(.ferrexFilled)
            } else if canRecord {
                if current { Button("Record programme") { plan(station, "programme", airing) } }
                else {
                    Button("Record programme") { plan(station, "programme", airing) }
                        .buttonStyle(.ferrexFilled)
                }
            }
            if canRecord && airing.genre != "film" && !booked {
                Button("Record series") { plan(station, "series", airing) }
            }
            Button("Channel schedule") {
                clearFeedback()
                previousStation = nil
                selection = BroadcastSelection(channel: station)
            }
        }
        .buttonStyle(.bordered).controlSize(.large).disabled(writing)
        if let description = airing.description { Text(description) }
        if !airing.categories.isEmpty {
            Text(airing.categories.joined(separator: " · ")).font(.callout).foregroundStyle(GuideInk.quiet)
        }
    }

    @ViewBuilder private func stationActions(_ station: Broadcast.Station, source: Broadcast.Source?) -> some View {
        let current = station.current(guide?.now ?? 0)?.id
        let capture = recorder?.recordingOn(station.id, current: current)
        let same = capture.map { current == nil || $0.programme.id == current } ?? false
        if let capture {
            Text("Recording now · " + capture.programme.airTime.label)
                .font(.headline).foregroundStyle(GuideInk.accent)
        }
        Button { watch(station) } label: { Label("Watch live", systemImage: "play.fill") }
            .buttonStyle(.ferrexFilled).tint(.ferrex(.playAction)).controlSize(.large)
        if let capture {
            Button { play(capture) } label: { Label("Watch from beginning", systemImage: "play.fill") }
                .buttonStyle(.bordered).controlSize(.large)
            if canEdit { Button("Recording options") { inspect(capture.id) }.disabled(writing) }
        }
        if let source, let limit = source.streams, limit > 0, source.in_use >= limit {
            Text(capture != nil ? "Watch from the start without using another tuner or provider connection." :
                "All streams are in use. If this channel won’t open, close a stream or try again later.")
                .font(.callout).foregroundStyle(GuideInk.quiet)
        }
        if canEdit && source?.can_record == true {
            let layout = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout())
            layout {
                if !same { Button("Record now") { plan(station, "now") } }
                Button("Set a timer") { plan(station, "timer") }
            }.buttonStyle(.bordered).controlSize(.large).disabled(writing)
        } else if canEdit { Text("Viewing only").foregroundStyle(GuideInk.quiet) }
        if canEdit {
            Divider()
            VStack(alignment: .leading, spacing: 12) {
                Button(station.favourite ? "Remove from favourites" : "Add to favourites") {
                    var pref = station.preference
                    pref.favourite.toggle()
                    submit(.init(op: "preference", channel: station.id, preference: pref))
                }
                Button(station.hidden ? "Show channel" : "Hide channel") {
                    var pref = station.preference
                    pref.hidden.toggle()
                    submit(.init(op: "preference", channel: station.id, preference: pref))
                }
                Menu(station.order.map { "Pinned · \($0)" } ?? "Order") {
                    if station.order != 1 {
                        Button("Move to top") { position(station, 1) }
                    }
                    if let pin = station.order {
                        if pin > 2 { Button("Move up") { position(station, pin - 1) } }
                        Button("Reset order") { position(station, nil) }
                    }
                }
            }.disabled(writing)
        }
    }

    private func position(_ station: Broadcast.Station, _ position: Int?) {
        var pref = station.preference
        pref.order = position
        submit(.init(op: "preference", channel: station.id, preference: pref))
    }

    private func plan(_ station: Broadcast.Station, _ kind: String, _ airing: Broadcast.Airing? = nil, at: Int? = nil) {
        let current = station.current(guide?.now ?? 0)
        let selected = kind == "now" ? current : airing
        clearFeedback()
        var value = Broadcast.Draft(channel: station.id, source: station.source, title: selected?.title ?? station.name,
                      episodic: kind == "series" || selected?.episodic == true,
                      schedule: .init(kind: kind, programme: airing?.id, new_only: kind == "series" ? false : nil))
        if kind == "timer", let guide {
            let start = max(at ?? filter.start ?? 0, guide.now)
            let minute = (start + 59) / 60 * 60
            value.start = Date(timeIntervalSince1970: Double(minute))
            if at != nil { value.minutes = station.gapMinutes(from: minute) }
        }
        value.stationName = station.name
        value.listing = selected.map { .init(start: $0.start, end: $0.end, end_inferred: $0.end_inferred) }
        if kind != "timer", guide?.checks_airing == true {
            value.expectedAiring = selected?.airTime
        }
        draft = value
    }


    private func disk(_ disk: Broadcast.Disk) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if disk.quota > 0 {
                ProgressView(value: Double(min(disk.used, disk.quota)), total: Double(disk.quota))
            }
            Text("\(bytes(disk.used)) recorded · \(bytes(disk.available)) available")
            Text("Trash can be restored for \(disk.trash_hours) hours. Protect keeps a recording out of automatic cleanup.")
                .foregroundStyle(GuideInk.quiet)
            if let problem = disk.problem { warning(problem) }
        }.font(.callout)
    }

    @ViewBuilder private func library(_ schedule: Broadcast.Recorder) -> some View {
        let selected = schedule.recordings.filter(group.includes)
        let kinds = group == .saved ? Set(selected.map { $0.programme.genre }).sorted() : []
        let kind = kinds.count > 1 && kinds.contains(category) ? category : ""
        let pickers = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout())
        pickers {
            Picker("Show", selection: $group) {
                ForEach(RecordingGroup.allCases, id: \.self) { option in
                    let count = option == .saved ? schedule.cards().count : schedule.recordings.filter(option.includes).count
                    Text("\(option.rawValue) · \(count)").tag(option)
                }
            }
            .onChange(of: group) { _, _ in clearFeedback(); category = "" }
            if kinds.count > 1 {
                Picker("Type", selection: Binding(get: { kind }, set: { category = $0 })) {
                    Text("All programmes").tag("")
                    ForEach(kinds, id: \.self) { name in
                        Text(name == "film" ? "Films" : (name == "sport" ? "Sports" : name.capitalized)).tag(name)
                    }
                }
            }
        }
        .pickerStyle(.menu)
        let issues = schedule.recordings.filter(RecordingGroup.issues.includes)
        if group == .saved && !issues.isEmpty {
            Button { group = .issues } label: {
                Label("Needs attention · \(issues.count)", systemImage: "exclamationmark.triangle")
            }
            .tint(.orange).buttonStyle(.bordered)
        }
        if group != .saved || schedule.storage.problem != nil { disk(schedule.storage) }
        if selected.isEmpty { emptyLibrary }
        else if group == .saved {
            let cards = schedule.cards(genre: kind)
            let columns = [GridItem(typeSize.isAccessibilitySize ? .flexible() : .adaptive(minimum: 286),
                                    spacing: 16, alignment: .top)]
            LazyVGrid(columns: columns, alignment: .leading, spacing: 18) {
                ForEach(cards) { entry in
                    BroadcastWatchTile(card: entry, play: { play(entry.lead) }, details: { inspect(entry.id) })
                        .id(entry.id)
                }
            }
        } else {
            ForEach(selected) { item in
                BroadcastActivity(job: item) { inspect(item.id) }.id(item.id)
            }
        }
        if group == .saved && schedule.storage.problem == nil { disk(schedule.storage) }
    }

    @ViewBuilder private var emptyLibrary: some View {
        switch group {
        case .trash: Text("Trash is empty.")
        case .issues: Text("No recording needs attention.")
        default:
            Text(group == .upcoming ? "Nothing scheduled yet." : "Your recordings will appear here as soon as they start.")
            if guide?.channels.isEmpty == false {
                Button("Browse Live TV") { tab = .guide }.buttonStyle(.bordered)
            }
        }
    }

    @ViewBuilder private func recordingDetail(_ item: Broadcast.Recording, schedule: Broadcast.Recorder) -> some View {
        let marks = schedule.editions(of: item.id)
        let mark = marks.first { $0.id == item.id }
        let status = [item.guideStatus, item.bytes > 0 ? bytes(item.bytes) : nil,
                      item.duration_ms > 0 ? GuideInk.time(UInt64(item.duration_ms)) : nil]
            .compactMap { $0 }.joined(separator: " · ")
        BroadcastHeading(airing: item.programme, station: item.station, moment: status, wide: grid)
        if let problem = item.problem { warning(problem) }
        if item.playable {
            if let mark, mark.resume && item.duration_ms > 0 {
                ProgressView(value: Double(min(item.duration_ms, mark.position_ms)), total: Double(item.duration_ms))
                    .tint(GuideInk.progress)
            }
            Button { play(item) } label: { Label(item.playLabel(mark: mark), systemImage: "play.fill") }
                .buttonStyle(.ferrexFilled).tint(.ferrex(.playAction)).controlSize(.large)
            if item.media != nil, mark?.resume == true {
                Button("Play from beginning") { play(item, replay: true) }
            }
        }
        if let media = item.media, item.playable {
            Button("Open library details") { open(item, media) }
        }
        if item.status == "conflict" { conflicts(item, schedule: schedule) }
        if let until = item.recover_until { Text("Recover until \(time(until))").font(.callout) }
        if item.shared == true {
            Text("Shared recording. Only the person who scheduled it can make changes.")
                .font(.callout).foregroundStyle(GuideInk.quiet)
        } else if item.permanent {
            Label("Permanently in your library", systemImage: "checkmark.circle").foregroundStyle(GuideInk.accent)
        } else if canEdit {
            recordingActions(item, schedule: schedule).disabled(writing).buttonStyle(.bordered)
        }
        if item.shared != true, ["conflict", "failed", "partial"].contains(item.status), guide?.sources.isEmpty == false {
            Button { showings(item.programme.title) } label: {
                Label("Search guide for this title", systemImage: "magnifyingglass")
            }.disabled(writing)
            Text("To book a second airing, turn on Allow repeats under More options.")
                .font(.caption).foregroundStyle(GuideInk.quiet)
        }
        if let description = item.programme.description { Text(description) }
        if marks.count > 1 {
            Text("Other episodes").font(.title3.bold())
            let siblings = Dictionary(schedule.recordings.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
            ForEach(marks) { sibling in
                if let row = siblings[sibling.id], row.id != item.id {
                    Button { inspect(row.id) } label: {
                        VStack(alignment: .leading, spacing: 5) {
                            Text(row.programme.context.isEmpty ? row.label : row.programme.context).font(.headline)
                            Text(sibling.watched ? "Watched" : (sibling.resume ? row.playLabel(mark: sibling) : time(row.start)))
                                .foregroundStyle(GuideInk.quiet)
                        }.multilineTextAlignment(.leading).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    }
                }
            }
        }
    }

    private func booking(_ row: Broadcast.Recording) -> String {
        let context = row.programme.context
        let place = context.isEmpty ? row.label : row.label + " · " + context
        return "\(place) · \(row.station) · \(row.bookingTime)"
    }

    private func otherAiring(_ row: Broadcast.Recording, status: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(status).font(.caption.bold()).foregroundStyle(GuideInk.quiet)
            Text(row.programme.airTime.label).font(.callout.bold())
            Text("\(row.station) · \(row.bookingTime)").font(.subheadline).foregroundStyle(GuideInk.quiet)
        }.accessibilityElement(children: .combine)
    }

    private func choiceCard(_ choice: Broadcast.AiringChoice, row: Broadcast.Recording,
                            other: Broadcast.Recording, schedule: Broadcast.Recorder) -> some View {
        let skip = booking(other)
        return VStack(alignment: .leading, spacing: 10) {
            otherAiring(other, status: "Would skip")
            Button(airingChoiceLabel(keep: row.label, skip: other.label)) {
                confirm = .init(title: "Record \(booking(row))?",
                                explanation: "Skip only this airing of " + skip + ". Both recording rules stay the same.",
                                action: "Record instead", destructive: false, command: choice.command)
            }.buttonStyle(.ferrexFilled)
                .accessibilityLabel("Record \(booking(row)) instead of \(skip)")
            if let rule = schedule.rules.first(where: { $0.id == other.rule }) {
                Button("Edit other rule · Priority \(rule.options.priority)") { revise(rule, schedule) }
            }
        }.disabled(writing).padding(14).frame(maxWidth: .infinity, alignment: .leading)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
    }

    @ViewBuilder private func conflicts(_ row: Broadcast.Recording, schedule: Broadcast.Recorder) -> some View {
        let offers = canEdit ? schedule.alternatives(row) : []
        if let rule = schedule.rules.first(where: { $0.id == row.rule }) {
            let slot = row.padded ? row.bookingTime : "No padding"
            Text("Priority \(rule.options.priority) · \(slot)")
                .font(.caption)
            ForEach(offers) { choice in
                if let other = schedule.recordings.first(where: { $0.id == choice.skip.id }) {
                    choiceCard(choice, row: row, other: other, schedule: schedule)
                }
            }
            if canEdit {
                let edit = Button("Change priority or padding") { revise(rule, schedule) }.disabled(writing)
                if offers.isEmpty { edit.buttonStyle(.ferrexFilled) }
                else { edit.buttonStyle(.bordered) }
            }
        }
        let remaining = (row.overlaps ?? []).filter { id in !offers.contains { $0.skip.id == id } }
        ForEach(remaining, id: \.self) { id in
            if let other = schedule.recordings.first(where: { $0.id == id && ($0.status == "upcoming" || $0.status == "recording") }) {
                VStack(alignment: .leading, spacing: 4) {
                    otherAiring(other, status: other.status == "recording" ? "Recording now" : "Also scheduled")
                    if canEdit, other.pending,
                       let rule = schedule.rules.first(where: { $0.id == other.rule }) {
                        Button("Edit overlapping rule · Priority \(rule.options.priority)") { revise(rule, schedule) }
                            .disabled(writing)
                    }
                }
            }
        }
    }

    private func play(_ job: Broadcast.Recording, replay: Bool = false) {
        if job.active {
            playing = .init(recording: job.id, title: job.label)
        } else if let media = job.media, job.playable {
            open(job, media, play: true, replay: replay)
        }
    }

    private func open(_ row: Broadcast.Recording, _ publication: Broadcast.Publication, play: Bool = false, replay: Bool = false) {
        guard opening == nil else { return }
        let caller = navigator.caller
        let id = row.id
        opening = id
        issue = nil
        let current: @MainActor () -> Bool = {
            navigator.caller == caller && opening == id && service.features.session == service.session &&
            recorder?.recordings.contains { $0.id == id && $0.playable && $0.media?.file == publication.file } == true
        }
        Task {
            defer { if opening == id { opening = nil } }
            do {
                let route = try await service.route(publication)
                guard current() else { return }
                if play, let player = store?.catalogPlayer {
                    let accepted = await player.playCatalogTitle(route, file: publication.file, caller: caller,
                                                                replay: replay, current: current)
                    if !accepted && current() {
                        issue = "Couldn’t start this edition. Close any other player or open its library details."
                    }
                } else {
                    navigator.openDetail(route, title: row.label, caller: caller, leaving: nil)
                }
            } catch {
                if current() { issue = "Couldn’t open this edition. Refresh the library and try again." }
            }
        }
    }

    private func stopButton(_ row: Broadcast.Recording) -> some View {
        Button(row.pending ? "Cancel recording" : "Stop recording", role: .destructive) {
            confirm = .init(title: row.label, explanation: row.pending ? "Skip just this airing." : "Keep the part already recorded.",
                            action: row.pending ? "Cancel recording" : "Stop now", destructive: true,
                            command: .init(op: "cancel", recording: row.id))
        }
    }

    @ViewBuilder private func recordingActions(_ row: Broadcast.Recording, schedule: Broadcast.Recorder) -> some View {
        if row.status == "deleted" {
            if row.recover_until != nil { Button("Restore") { submit(.init(op: "restore", recording: row.id)) } }
        } else if !row.permanent {
            if row.status == "upcoming", let rule = schedule.rules.first(where: { $0.id == row.rule }) {
                Button("Change priority or padding") { revise(rule, schedule) }
            }
            if row.pending || row.status == "recording" { stopButton(row) }
            if ["failed", "conflict", "cancelled"].contains(row.status), row.end > schedule.now || row.bytes > 0 {
                Button("Retry") { submit(.init(op: "retry", recording: row.id)) }
            }
            if let change = row.protectionChange {
                Button(row.protected ? "Remove protection" : "Protect") {
                    submit(change)
                }
                .accessibilityHint(row.protected
                    ? "Allow automatic cleanup after recording."
                    : "Keep this recording in Recordings and skip automatic cleanup.")
            }
            if row.media != nil {
                Text("Protect keeps this edition in Recordings and skips automatic cleanup. Add to Library keeps it permanently with its watch history.")
                    .font(.callout).foregroundStyle(GuideInk.quiet)
                let targets = schedule.destinations.filter {
                    $0.sources.contains(row.source) && $0.series == (row.media?.series != nil)
                }
                if targets.isEmpty {
                    Text("No eligible library. Check the library type, who can watch it and whether you can add recordings.")
                        .font(.caption).foregroundStyle(GuideInk.quiet)
                } else {
                    Menu("Add to Library") {
                        ForEach(targets) { destination in
                            Button(destination.name) {
                                confirm = .init(title: "Add to \(destination.name)?",
                                    explanation: "Keep this edition permanently with its viewing history. DVR cleanup will leave it in place.",
                                    action: "Add to Library", destructive: false,
                                    command: .init(op: "retain", recording: row.id, library: destination.id))
                            }
                        }
                    }
                }
            }
            if !row.pending && !row.active {
                Button("Move to Trash", role: .destructive) {
                    confirm = .init(title: row.label,
                        explanation: "You can restore this recording for \(schedule.storage.trash_hours) hours.",
                        action: "Move to Trash", destructive: true, command: .init(op: "delete", recording: row.id))
                }
            }
        }
    }

    private func revise(_ rule: Broadcast.Rule, _ recorder: Broadcast.Recorder) {
        let sample = recorder.recordings.first { $0.rule == rule.id }
        let episodic = rule.schedule.kind == "series" || sample?.programme.episodic == true
        draft = .init(channel: rule.channel, source: rule.source, title: rule.title, episodic: episodic,
                      schedule: rule.schedule, rule: rule.id, options: rule.options)
    }

    @ViewBuilder private func rules(_ schedule: Broadcast.Recorder) -> some View {
        if schedule.rules.isEmpty {
            Text(guide?.access == .live ? "No rules yet. Choose a programme or a channel in Live TV." : "No recording rules.")
        }
        ForEach(schedule.rules) { rule in
            VStack(alignment: .leading, spacing: 8) {
                Text(rule.title).font(.headline)
                Text("\(rule.schedule.kind.capitalized) · Priority \(rule.options.priority)")
                if rule.schedule.new_only == true { Text("New episodes only") }
                if let days = rule.schedule.weekdays, !days.isEmpty {
                    Text(BroadcastEditor.dayNames(days).joined(separator: ", "))
                }
                if let problem = rule.problem { warning(problem) }
                if canEdit {
                    Button("Edit options") { revise(rule, schedule) }
                    Button("Cancel rule", role: .destructive) {
                        confirm = .init(title: "Cancel \(rule.title)?", explanation: "Skip future recordings from this rule. Keep existing recordings.",
                                        action: "Cancel rule", destructive: true, command: .init(op: "cancel_rule", rule: rule.id))
                    }
                }
            }
            .disabled(writing).padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
        }
    }
}

private struct BroadcastClock: View {
    let guide: Broadcast.Guide
    let anchor: Int
    let fixed: Bool
    let move: (Int) -> Void
    let reset: () -> Void
    @State private var editing = false
    @State private var selected = Date()
    @Environment(\.dynamicTypeSize) private var size

    private var time: Date { Date(timeIntervalSince1970: Double(fixed ? anchor : guide.now)) }
    private var clock: Date { Date(timeIntervalSince1970: Double(guide.now)) }

    private var label: String {
        let date = Calendar.current.isDate(time, inSameDayAs: clock) ? "Today"
            : time.formatted(.dateTime.weekday().month().day())
        return date + " · " + time.formatted(date: .omitted, time: .shortened)
    }

    var body: some View {
        HStack(spacing: 0) {
            earlier
            Spacer(minLength: 0)
            Button {
                selected = time
                editing = true
            } label: {
                HStack(spacing: 6) {
                    if size <= .large { Image(systemName: "calendar") }
                    Text(label).font(.callout.weight(.semibold))
                }.frame(minHeight: 44)
            }
            .accessibilityHint("Choose date and time")
            if fixed {
                Spacer(minLength: 4)
                Button(action: reset) {
                    if size.isAccessibilitySize { Image(systemName: "dot.radiowaves.left.and.right").frame(width: 44, height: 44) }
                    else { Text("Now").frame(minWidth: 44, minHeight: 44) }
                }.accessibilityLabel("Return to now")
            }
            Spacer(minLength: 0)
            later
        }
        .sheet(isPresented: $editing) { picker }
    }

    private var picker: some View {
        // Use the clock that supplied the listings, even if the phone's clock is off.
        let range = clock.addingTimeInterval(-23 * 3600)...clock.addingTimeInterval(20 * 86400)
        return NavigationStack {
            Form {
                DatePicker("Day", selection: $selected, in: range, displayedComponents: .date)
                DatePicker("Time", selection: $selected, in: range, displayedComponents: .hourAndMinute)
                Button("Return to now") {
                    editing = false
                    reset()
                }
            }
            .navigationTitle("Guide time")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { editing = false } label: { Image(systemName: "xmark") }.accessibilityLabel("Cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Go") {
                        editing = false
                        move(Int(selected.timeIntervalSince1970))
                    }
                }
            }
        }
        .tint(GuideInk.accent)
        .presentationDetents([.medium, .large])
    }

    private var earlier: some View {
        Button { move(anchor - Broadcast.Filter.window) } label: {
            Image(systemName: "chevron.left").frame(minWidth: 44, minHeight: 44)
        }
        .disabled(anchor - Broadcast.Filter.window < guide.now - 86300).accessibilityLabel("Earlier")
    }
    private var later: some View {
        Button { move(anchor + Broadcast.Filter.window) } label: {
            Image(systemName: "chevron.right").frame(minWidth: 44, minHeight: 44)
        }
        .disabled(anchor + 2 * Broadcast.Filter.window > guide.now + 21 * 86400).accessibilityLabel("Later")
    }
}
