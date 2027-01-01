import SwiftUI
import FerrexDesign
import FerrexFoundation

enum BroadcastTab: String, CaseIterable {
    case guide = "Live TV"
    case recordings = "Recordings"
    case rules = "Rules"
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
        Button { guide.broadcast = .guide } label: { Label("Live TV", systemImage: "antenna.radiowaves.left.and.right") }
        Button { guide.broadcast = .recordings } label: { Label("Recordings", systemImage: "record.circle") }
    }
}

private struct BroadcastSelection: Identifiable {
    var channel: Broadcast.Station
    var airing: Broadcast.Airing?
    var id: String { airing?.id ?? channel.id }
}

private enum RecordingGroup: String, CaseIterable {
    case all = "All"
    case current = "Recording"
    case upcoming = "Upcoming"
    case saved = "Ready"
    case issues = "Needs attention"
    case trash = "Trash"

    func includes(_ row: Broadcast.Recording) -> Bool {
        switch self {
        case .all: row.status != "deleted"
        case .current: row.active
        case .upcoming: row.pending
        case .saved: row.media != nil && row.status != "deleted"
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
    @State private var group = RecordingGroup.all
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
        VStack(spacing: 8) {
            HStack {
                Button { back() } label: {
                    Label(selection == nil ? "Channels" : "Guide", systemImage: "chevron.left")
                }
                Spacer()
                if writing || reading { ProgressView() }
                Button { Task { await load() } } label: { Image(systemName: "arrow.clockwise").frame(minWidth: 44, minHeight: 44) }
                    .disabled(reading || writing).accessibilityLabel("Refresh")
            }
            .padding(.horizontal)
            if selection == nil {
                if typeSize.isAccessibilitySize {
                    tabs.pickerStyle(.menu).frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal)
                } else {
                    tabs.pickerStyle(.segmented).padding(.horizontal)
                }
            }
            ScrollViewReader { proxy in
                PageScrollView(proxy) {
                    LazyVStack(alignment: .leading, spacing: 16) {
                        Color.clear.frame(height: 1).id("broadcast-top")
                        if !service.session.fullAccess {
                            Text("Sign in with a password to change favourites or recordings.")
                                .font(.callout).foregroundStyle(GuideInk.quiet)
                        }
                        if let selection { programme(selection) }
                        else if tab == .guide { guideContent }
                        else if let recorder {
                            disk(recorder.storage)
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
                    service.features.channelGuide.broadcast = value
                    proxy.scrollTo("broadcast-top", anchor: .top)
                }
                .onChange(of: selection?.id) { _, _ in proxy.scrollTo("broadcast-top", anchor: .top) }
                .onChange(of: filter) { _, _ in proxy.scrollTo("broadcast-top", anchor: .top) }
            }
        }
        .tint(GuideInk.accent)
        .background { FerrexGround() }
        .ferrexFeedback(feedback)
        .task(id: filter) {
            await load()
            while !Task.isCancelled {
                let interval = guide?.initializing == true && !refresh.failed ? 3 : (tab == .guide ? 45 : 10)
                do { try await Task.sleep(for: .seconds(interval)) } catch { return }
                if phase == .active && playing == nil && draft == nil && !writing && !reading { await load(silent: true) }
            }
        }
        .onChange(of: phase) { _, next in
            if next == .active && !writing && !reading { Task { await load(silent: true) } }
        }
        .onChange(of: tab) { _, _ in
            if !reading && !writing { Task { await load() } }
        }
        .sheet(item: $draft) { value in
            BroadcastEditor(draft: value, destinations: recorder?.destinations ?? []) { command in
                try await write(command)
                draft = nil
                selection = nil
                tab = .recordings
                group = .all
            }
        }
        .fullScreenCover(item: $playing) { tune in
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

    private var tabs: some View {
        Picker("Television", selection: $tab) {
            ForEach(BroadcastTab.allCases, id: \.self) { Text($0.rawValue) }
        }
    }

    private func back() {
        if selection != nil { selection = nil }
        else {
            generation = UUID()
            service.features.channelGuide.broadcast = nil
        }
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
        if let notice { reports.append(FerrexFeedback(notice, kind: .toast)) }
        return reports
    }

    private func load(silent: Bool = false) async {
        guard !writing else { return }
        let id = UUID()
        generation = id
        if !silent { reading = true; refresh = BroadcastRefresh() }
        defer { if generation == id { reading = false } }
        do {
            let request = filter
            let view = try await service.guide(request)
            guard generation == id else { return }
            guide = view
            lineup = request
            let schedule = view.hasRecorder ? try await service.recordings() : nil
            guard generation == id else { return }
            recorder = schedule
            refresh.finish(nil, automatic: silent)
        } catch {
            guard generation == id, !Task.isCancelled else { return }
            refresh.finish(error, automatic: silent)
        }
    }

    static func problem(_ error: Error) -> String {
        switch error as? NativeRequestError {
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
        if command.op == "schedule" || command.op == "revise" {
            notice = result.recordings.contains(where: { $0.status == "conflict" })
                ? "Schedule saved. Check Needs attention for conflicts." : "Schedule saved."
        } else { notice = nil }
    }

    private func submit(_ command: Broadcast.Command) {
        guard !writing else { return }
        Task {
            do { try await write(command) }
            catch { issue = Self.problem(error) }
        }
    }

    private func warning(_ text: String) -> some View {
        Label(text, systemImage: "exclamationmark.triangle")
            .font(.callout).foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
    }

    private func time(_ epoch: Int, day: Bool = true) -> String {
        Date(timeIntervalSince1970: Double(epoch)).formatted(date: day ? .abbreviated : .omitted, time: .shortened)
    }

    private func bytes(_ value: Int) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(value), countStyle: .file)
    }


    @ViewBuilder private var guideContent: some View {
        HStack {
            Image(systemName: "magnifyingglass").foregroundStyle(GuideInk.quiet)
            TextField("Channel or programme", text: $search).submitLabel(.search).onSubmit(find)
            if !search.isEmpty {
                Button { search = ""; find() } label: { Image(systemName: "xmark.circle.fill") }
                    .accessibilityLabel("Clear search")
            }
            Button("Find", action: find)
        }
        .padding(12).background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 12))
        HStack {
            Button {
                filter.favourites.toggle()
                filter.offset = 0
            } label: {
                Label("Favourites", systemImage: filter.favourites ? "star.fill" : "star")
            }
            Spacer()
            Menu {
                Toggle("Include hidden", isOn: Binding(get: { filter.hidden }, set: {
                    filter.hidden = $0
                    filter.offset = 0
                }))
                Button("Reset guide") { search = ""; filter = Broadcast.Filter() }
            } label: {
                Image(systemName: "line.3.horizontal.decrease.circle").frame(minWidth: 44, minHeight: 44)
            }.accessibilityLabel("Filter")
        }
        if let guide {
            BroadcastClock(guide: guide, move: move) {
                if filter.start == nil && filter.offset == 0 { Task { await load() } }
                else { filter.start = nil; filter.offset = 0 }
            }
            if guide.end - guide.start >= 86400 {
                Text("Matches through \(time(guide.end))").font(.caption).foregroundStyle(GuideInk.quiet)
            }
            ForEach(guide.sources) { source in
                VStack(alignment: .leading, spacing: 4) {
                    Text("\(source.name) · \(source.usage(loading: guide.initializing == true))")
                        .font(.caption).foregroundStyle(GuideInk.quiet)
                    if let problem = source.problem { warning(problem) }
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
            ForEach(guide.channels) { row in station(row, now: guide.now, planned: planned) }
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
        filter.search = String(search.prefix(160))
        filter.offset = 0
    }

    private func move(_ start: Int) {
        filter.start = start
        filter.offset = 0
    }

    private func station(_ row: Broadcast.Station, now: Int, planned: [String: Broadcast.Recording]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Button {
                    selection = BroadcastSelection(channel: row)
                } label: {
                    VStack(alignment: .leading) {
                        Text(row.label).font(.headline)
                        if row.hidden { Text("Hidden").font(.caption) }
                    }
                }
                Spacer()
                if service.session.fullAccess {
                    Button {
                        var preference = row.preference
                        preference.favourite.toggle()
                        submit(.init(op: "preference", channel: row.id, preference: preference))
                    } label: { Image(systemName: row.favourite ? "star.fill" : "star").frame(minWidth: 44, minHeight: 44) }
                        .accessibilityLabel(row.favourite ? "Remove favourite" : "Add favourite").disabled(writing)
                }
                Button { watch(row) } label: { Image(systemName: "play.circle.fill").font(.title2).frame(minWidth: 44, minHeight: 44) }
                    .accessibilityLabel("Watch \(row.name)")
            }
            if row.programmes.isEmpty {
                Text("No programme information").font(.callout).foregroundStyle(GuideInk.quiet)
                Button("Channel and timers") { selection = BroadcastSelection(channel: row) }
            } else {
                ScrollView(.horizontal) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(row.programmes) { airing in
                            card(row, airing: airing, now: now, match: planned[airing.id])
                        }
                    }
                    .padding(.bottom, 6)
                }
            }
        }
        .padding(14)
        .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 16))
    }

    private func card(_ row: Broadcast.Station, airing: Broadcast.Airing, now: Int, match: Broadcast.Recording?) -> some View {
        let current = airing.start <= now && airing.end > now
        return Button {
            selection = BroadcastSelection(channel: row, airing: airing)
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                Text((current ? "LIVE  " : "") + time(airing.start, day: !current && !filter.search.isEmpty) + " – " + time(airing.end, day: false))
                    .font(.caption.bold()).foregroundStyle(current ? GuideInk.accent : GuideInk.quiet)
                if let match { badge(match) }
                Text(airing.title).font(.body.weight(.medium)).lineLimit(2)
                if !airing.context.isEmpty { Text(airing.context).font(.caption).lineLimit(2).foregroundStyle(GuideInk.quiet) }
                if current {
                    ProgressView(value: Double(now - airing.start) / Double(max(1, airing.end - airing.start)))
                        .tint(GuideInk.progress)
                }
            }
            .multilineTextAlignment(.leading)
            .frame(width: 215, alignment: .leading)
            .padding(10)
            .background(GuideInk.accent.opacity(current ? 0.14 : 0.045), in: RoundedRectangle(cornerRadius: 10))
        }.buttonStyle(.plain)
    }

    private func badge(_ match: Broadcast.Recording) -> some View {
        let conflict = match.status == "conflict"
        return Label(match.guideStatus, systemImage: conflict ? "exclamationmark.triangle" : "record.circle")
            .font(.caption.bold()).foregroundStyle(conflict ? Color.orange : GuideInk.accent)
    }

    private func watch(_ station: Broadcast.Station) {
        playing = .init(channel: station.id, title: station.label)
    }

    @ViewBuilder private func programme(_ selected: BroadcastSelection) -> some View {
        let station = selected.channel
        let source = guide?.sources.first { $0.id == station.source }
        Text(station.label).font(.headline).foregroundStyle(GuideInk.accent)
        if let airing = selected.airing {
            Text(airing.title).font(.largeTitle.bold())
            Text("\(time(airing.start)) – \(time(airing.end, day: false))").font(.headline)
            if !airing.context.isEmpty { Text(airing.context) }
            if !airing.categories.isEmpty { Text(airing.categories.joined(separator: " · ")).foregroundStyle(GuideInk.quiet) }
            if let description = airing.description { Text(description) }
        } else if let group = station.group { Text(group) }
        Button { watch(station) } label: { Label("Watch live", systemImage: "play.fill") }
            .buttonStyle(.borderedProminent)
        if service.session.fullAccess && source?.can_record == true {
            VStack(alignment: .leading, spacing: 8) {
                if let airing = selected.airing {
                    if let recorder, let match = recorder.byAiring[airing.id] {
                        badge(match)
                        if let problem = match.problem { warning(problem) }
                        if match.active {
                            Button("Watch from beginning") { playing = .init(recording: match.id, title: match.label) }
                        }
                        recordingActions(match, schedule: recorder)
                    } else if airing.end > (guide?.now ?? 0) {
                        Button("Record programme") { plan(station, "programme", airing) }
                    }
                    if airing.genre != "film" {
                        Button("Record series") { plan(station, "series", airing) }
                    }
                }
                Button("Record now") { plan(station, "now") }
                Button("Set a timer") { plan(station, "timer") }
            }
            .buttonStyle(.bordered)
            .disabled(writing)
        } else if service.session.fullAccess { Text("Viewing only").foregroundStyle(GuideInk.quiet) }
        if service.session.fullAccess {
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

    private func plan(_ station: Broadcast.Station, _ kind: String, _ airing: Broadcast.Airing? = nil) {
        let current = station.programmes.first { $0.start <= (guide?.now ?? 0) && $0.end > (guide?.now ?? 0) }
        let selected = kind == "now" ? current : airing
        draft = .init(channel: station.id, source: station.source, title: selected?.title ?? station.name,
                      episodic: kind == "series" || selected?.episodic == true,
                      schedule: .init(kind: kind, programme: airing?.id, new_only: kind == "series" ? false : nil))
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
        let rows = selected.filter { kind.isEmpty || $0.programme.genre == kind }
        let pickers = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout())
        pickers {
            Picker("Show", selection: $group) {
                ForEach(RecordingGroup.allCases, id: \.self) { Text($0.rawValue) }
            }
            .onChange(of: group) { _, _ in category = "" }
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
        if rows.isEmpty { Text("No recordings here").foregroundStyle(GuideInk.quiet) }
        ForEach(rows) { item in
            VStack(alignment: .leading, spacing: 8) {
                Text(item.label).font(.headline)
                if !item.programme.context.isEmpty { Text(item.programme.context).font(.callout) }
                Text("\(item.station) · \(time(item.start)) – \(time(item.end, day: false))")
                    .font(.caption).foregroundStyle(GuideInk.quiet)
                Text([item.status.capitalized, item.shared == true ? "Shared" : (item.permanent ? "In library" : (item.protected ? "Protected" : nil)),
                      item.bytes > 0 ? bytes(item.bytes) : nil].compactMap { $0 }.joined(separator: " · "))
                    .font(.callout.bold()).foregroundStyle(GuideInk.accent)
                if let problem = item.problem { warning(problem) }
                if item.status == "conflict" { conflicts(item, schedule: schedule) }
                if item.shared != true, ["conflict", "failed", "partial"].contains(item.status), guide?.sources.isEmpty == false {
                    Button {
                        let week = filter.showings(of: item.programme.title)
                        search = week.search
                        notice = nil
                        filter = week
                        tab = .guide
                    } label: {
                        Label("Search guide for this title", systemImage: "magnifyingglass")
                    }
                    .disabled(writing)
                    Text("Check the episode before booking. To record another copy, choose Allow repeats.")
                        .font(.caption).foregroundStyle(GuideInk.quiet)
                }
                if let until = item.recover_until { Text("Recover until \(time(until))").font(.caption) }
                if let publication = item.media {
                    Button { open(item, publication) } label: { Label("Open to play or resume", systemImage: "play.circle") }
                } else if item.active {
                    Button("Watch from beginning") { playing = .init(recording: item.id, title: item.label) }
                }
                if item.shared == true {
                    Text("Shared recording. Only the person who scheduled it can make changes.")
                        .font(.caption).foregroundStyle(GuideInk.quiet)
                } else if service.session.fullAccess {
                    recordingActions(item, schedule: schedule).disabled(writing)
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
        }
    }

    @ViewBuilder private func conflicts(_ row: Broadcast.Recording, schedule: Broadcast.Recorder) -> some View {
        if let rule = schedule.rules.first(where: { $0.id == row.rule }) {
            Text("Priority \(rule.options.priority) · Times include padding").font(.caption)
        }
        ForEach(row.overlaps ?? [], id: \.self) { id in
            if let other = schedule.recordings.first(where: { $0.id == id && ($0.status == "upcoming" || $0.status == "recording") }) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(other.status == "recording" ? "Recording now" : "Also scheduled")
                        .font(.caption.bold()).foregroundStyle(GuideInk.quiet)
                    Text(other.label).font(.callout.bold())
                    Text("\(other.station) · \(time(other.start)) – \(time(other.end, day: false))").font(.caption)
                    if service.session.fullAccess, other.pending,
                       let rule = schedule.rules.first(where: { $0.id == other.rule }) {
                        Button("Edit overlapping rule · Priority \(rule.options.priority)") { revise(rule, schedule) }
                            .disabled(writing)
                    }
                }
            }
        }
    }

    private func open(_ row: Broadcast.Recording, _ publication: Broadcast.Publication) {
        let caller = navigator.caller
        Task {
            do {
                let route = try await service.route(publication)
                guard navigator.caller == caller else { return }
                navigator.openDetail(route, title: row.label, caller: caller, leaving: nil)
            } catch { issue = "Couldn’t open this edition. Refresh the library and try again." }
        }
    }

    @ViewBuilder private func recordingActions(_ row: Broadcast.Recording, schedule: Broadcast.Recorder) -> some View {
        if row.status == "deleted" {
            if row.recover_until != nil { Button("Restore") { submit(.init(op: "restore", recording: row.id)) } }
        } else if !row.permanent {
            if row.pending, let rule = schedule.rules.first(where: { $0.id == row.rule }) {
                Button("Change priority or padding") { revise(rule, schedule) }
            }
            if row.pending || row.status == "recording" {
                Button(row.pending ? "Cancel recording" : "Stop recording", role: .destructive) {
                    confirm = .init(title: row.label, explanation: row.pending ? "Skip just this airing." : "Keep the part already recorded.",
                                    action: row.pending ? "Cancel recording" : "Stop now", destructive: true,
                                    command: .init(op: "cancel", recording: row.id))
                }
            }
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
        if schedule.rules.isEmpty { Text("No rules yet. Choose a programme or a channel in Live TV.") }
        ForEach(schedule.rules) { rule in
            VStack(alignment: .leading, spacing: 8) {
                Text(rule.title).font(.headline)
                Text("\(rule.schedule.kind.capitalized) · Priority \(rule.options.priority)")
                if rule.schedule.new_only == true { Text("New episodes only") }
                if let days = rule.schedule.weekdays, !days.isEmpty {
                    Text(BroadcastEditor.dayNames(days).joined(separator: ", "))
                }
                if let problem = rule.problem { warning(problem) }
                if service.session.fullAccess {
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
    let move: (Int) -> Void
    let reset: () -> Void

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 4) { earlier; now; calendar; later }
                .fixedSize(horizontal: true, vertical: false)
            VStack(spacing: 4) {
                calendar
                HStack { earlier; Spacer(); now; Spacer(); later }
            }
        }.font(.callout)
    }

    private var earlier: some View {
        Button { move(guide.start - 6 * 3600) } label: {
            Image(systemName: "chevron.left").frame(minWidth: 44, minHeight: 44)
        }
        .disabled(guide.start <= guide.now - 18 * 3600).accessibilityLabel("Earlier")
    }
    private var later: some View {
        Button { move(guide.end) } label: {
            Image(systemName: "chevron.right").frame(minWidth: 44, minHeight: 44)
        }
        .disabled(guide.end >= guide.now + 20 * 86400).accessibilityLabel("Later")
    }
    private var now: some View {
        Button(action: reset) { Text("Now").frame(minWidth: 44, minHeight: 44) }
    }
    private var calendar: some View {
        // Use the clock that supplied the listings, even if the phone's clock is off.
        let base = Date(timeIntervalSince1970: Double(guide.now))
        let range = base.addingTimeInterval(-23 * 3600)...base.addingTimeInterval(20 * 86400)
        let selection = Binding(
            get: { Date(timeIntervalSince1970: Double(guide.start)) },
            set: { move(Int($0.timeIntervalSince1970)) }
        )
        return ViewThatFits(in: .horizontal) {
            DatePicker("Guide time", selection: selection, in: range)
                .labelsHidden().accessibilityLabel("Guide time").fixedSize()
            VStack(spacing: 6) {
                DatePicker("Day", selection: selection, in: range, displayedComponents: .date)
                    .labelsHidden().accessibilityLabel("Guide date")
                DatePicker("Time", selection: selection, in: range, displayedComponents: .hourAndMinute)
                    .labelsHidden().accessibilityLabel("Guide time")
            }
        }
    }
}
