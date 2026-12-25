import SwiftUI
import FerrexDesign

/// How the server is, who is watching, and what it does (Android's Server screen). It asks while it
/// is open and the app is in front.
struct ServerPageView: View {
    let watch: ServerWatch
    /// They tell which parts and buttons there are.
    let rights: AccountPermissions
    @State private var toasts = FerrexToastCenter()
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL

    var body: some View {
        @Bindable var binding = watch
        // On a direct connection it is known only once the server has told how it is.
        let console = scenePhase == .active ? watch.console() : nil
        TimelineView(.everyMinute) { _ in
            ServerList(watch: watch, rights: rights, clock: ServerClock(now: watch.now)) { open($0) }
        }
        .ferrexToastHost(toasts)
        .settingsPage(SettingsRoute.server.settingsTitle)
        .task(id: scenePhase) {
            if scenePhase == .active { await watch.follow() }
        }
        .task(id: console) { await watch.lookForConsole(at: console) }
        .onChange(of: watch.notice) { _, notice in
            guard let notice else { return }
            toasts.show(notice.text, tone: notice.wrong ? .error : .secondary,
                        duration: notice.wrong ? .seconds(10) : FerrexToastCenter.defaultDuration)
            watch.heard(notice)
        }
        .alert(watch.question?.stopQuestion ?? "", isPresented: $binding.isAsking, presenting: watch.question) { viewer in
            Button("Stop", role: .destructive) { watch.stop(viewer) }
            Button("Cancel", role: .cancel) {}
        } message: { viewer in
            Text(viewer.stopConsequence)
        }
    }

    private func open(_ page: String?) {
        guard let url = watch.console(page: page) else { return }
        openURL(url) { accepted in
            if !accepted { toasts.show("The browser did not open.", tone: .error) }
        }
    }
}

private extension AccountPermissions {
    /// Stops what somebody watches, has the server look again, and tries failed work again.
    var runsJobs: Bool { allows("server:manage_tasks") }
}

private extension ServerPart {
    /// What this account may not see is not waited for either. The server decides that, `rights` only
    /// tell it sooner.
    func isFor(_ rights: AccountPermissions, _ needed: [String]) -> Bool {
        denied == nil && (known != nil || rights.allowsAny(needed))
    }
}

/// What is on the page. It is a view of its own, so that it is drawn again with every answer and not
/// only when a minute is over.
private struct ServerList: View {
    let watch: ServerWatch
    let rights: AccountPermissions
    let clock: ServerClock
    /// Opens a page of the console.
    let open: @MainActor (String?) -> Void

    /// Where the browser finds the console, if it can.
    private var address: URL? { watch.console() }

    var body: some View {
        List {
            if let loss = watch.loss {
                ServerBand(calls: true) { ServerLines(loss.said(clock)) }
            }
            if let refusal {
                SettingsNote(refusal).settingsRow()
            }
            health
            watching
            work
            console
        }
        .settingsList()
        .refreshable { await watch.refresh() }
    }

    /// An account that may see nothing at all hears why. Otherwise a part is just left out.
    private var refusal: String? {
        let refused = [watch.health.denied, watch.playback.denied, watch.libraries.denied, watch.jobs.denied]
        guard !refused.contains(nil) else { return nil }
        return refused.compactMap { $0 }.first { !$0.isEmpty } ?? "Your account may not do this"
    }

    @ViewBuilder
    private var health: some View {
        let health = watch.health
        if health.isFor(rights, AccountPermissions.work) {
            Section {
                if let known = health.known {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(known.summary)
                            .font(.title3.weight(.semibold))
                            .foregroundStyle(SettingsPalette.text)
                        ServerLines(known.about(clock), health.why)
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(.isHeader)
                    .settingsRow()
                    ForEach(ServerRow.all(known.needs) { $0.key }) { row in
                        ServerNeedRow(need: row.value, clock: clock, watch: watch, rights: rights,
                                      open: address == nil || watch.hasNoConsole ? nil : open)
                    }
                } else {
                    ServerStatus(why: health.why)
                }
            } header: {
                SettingsSectionHeader("How it is")
            }
        }
    }

    @ViewBuilder
    private var watching: some View {
        let playback = watch.playback
        if playback.isFor(rights, AccountPermissions.viewers) {
            Section {
                if let known = playback.known {
                    ServerLines(known.summary, playback.why).settingsRow()
                    // Without a single picture, as from an older server, the room is better used for words.
                    let pictures = known.watching.contains { $0.backdrop != nil }
                    ForEach(ServerRow.all(known.watching) { $0.key?.written ?? "\($0.user) \($0.device ?? "") \($0.title)" }) { row in
                        ServerViewerRow(viewer: row.value, watch: watch, rights: rights, pictures: pictures)
                    }
                } else {
                    ServerStatus(why: playback.why)
                }
            } header: {
                SettingsSectionHeader("Watching now")
            }
        }
    }

    @ViewBuilder
    private var work: some View {
        let libraries = watch.libraries
        let jobs = watch.jobs
        if seesLibraries || seesJobs {
            let scanned = (libraries.known?.all ?? []).filter { $0.scan != nil }
            let others = jobs.known?.others(scans: libraries.known != nil) ?? []
            let tasks = (jobs.known?.regular ?? []).filter(\.running)
            Section {
                workStatus(idle: scanned.isEmpty && others.isEmpty && tasks.isEmpty)
                ForEach(ServerRow.all(scanned) { $0.id }) { row in
                    ServerScanRow(library: row.value, watch: watch, rights: rights)
                }
                ForEach(ServerRow.all(others) { $0.kind }) { row in
                    LabeledContent(row.value.title, value: row.value.numbers).modifier(ServerWorkLine())
                }
                ForEach(ServerRow.all(tasks) { $0.task }) { row in
                    LabeledContent(row.value.title, value: "Running now").modifier(ServerWorkLine())
                }
            } header: {
                SettingsSectionHeader("Scans and jobs")
            }
            if let known = jobs.known, let failures = known.failures {
                Section {
                    ForEach(ServerRow.all(known.failed) { $0.which.written }) { row in
                        ServerFailureRow(failure: row.value, clock: clock, watch: watch, rights: rights)
                    }
                } header: {
                    SettingsSectionHeader(failures)
                }
            }
        }
    }

    private var seesLibraries: Bool { watch.libraries.isFor(rights, AccountPermissions.libraries) }
    private var seesJobs: Bool { watch.jobs.isFor(rights, AccountPermissions.work) }

    /// An older server has neither scans nor jobs, and it is enough to say so once.
    @ViewBuilder
    private func workStatus(idle: Bool) -> some View {
        let libraries = watch.libraries
        let jobs = watch.jobs
        let why = [seesLibraries ? libraries.why : nil, seesJobs ? jobs.why : nil].compactMap { $0 }
        let waiting = seesLibraries && libraries.known == nil || seesJobs && jobs.known == nil
        if let first = why.first {
            ServerStatus(why: first)
            if let second = why.last, second != first { ServerStatus(why: second) }
        } else if waiting {
            ServerStatus(why: nil)
        } else if idle {
            ServerStatus(why: "Nothing to do")
        }
    }

    @ViewBuilder
    private var console: some View {
        let more = rights.isAdministrator ? "Settings, backups, people and logs are" : "What else this account may do is"
        let health = watch.health
        // Until the server has told how it is, nobody knows whether a direct connection needs these words.
        if address != nil || health.known != nil || health.over || !rights.allowsAny(AccountPermissions.work) {
            Section {
                if let address, !watch.hasNoConsole {
                    Button { open(nil) } label: {
                        SettingsRowLabel(title: "Open the whole console",
                                         detail: "\(more) there. It opens in the browser at \(address.absoluteString)",
                                         symbol: "safari")
                    }
                    .settingsRow()
                } else if let address {
                    SettingsNote(ServerWords.noConsole(at: address)).settingsRow()
                } else {
                    SettingsNote("\(more) in the server's console. \(ServerWords.noWebAddress(rights))").settingsRow()
                }
            }
        }
    }
}

/// How many things on the server need somebody. It is on the way to the Server page.
struct ServerSign: View {
    let calls: Int

    var body: some View {
        if calls > 0 {
            Text("\(calls)")
                .font(.caption2.weight(.bold))
                .foregroundStyle(SettingsPalette.canvas)
                .padding(.horizontal, 5)
                .padding(.vertical, 1)
                .background(Capsule().fill(ServerInk.calls))
                // The words beside it, or the button around it, say the same.
                .accessibilityHidden(true)
        }
    }
}

/// What needs somebody is amber, always together with a sign or a number.
enum ServerInk {
    static let calls = FerrexColorRole.warning.color
}

/// Something that does not go away by itself, with what can be done about it.
private struct ServerNeedRow: View {
    let need: ServerNeed
    let clock: ServerClock
    let watch: ServerWatch
    let rights: AccountPermissions
    /// Opens a page of the console, if a browser can.
    let open: (@MainActor (String?) -> Void)?

    var body: some View {
        ServerBand(calls: need.calls) {
            ServerLines(title: need.title, need.said(clock))
            switch need.remedy {
            case .lookAgain:
                if rights.runsJobs {
                    Button(watch.isLooking ? "Checking…" : "Check again") { watch.lookAgain(at: need) }
                        .buttonStyle(.bordered)
                        .disabled(watch.isLooking)
                }
            case .console(let page, let word, let needed):
                if let open, rights.allowsAny(needed) {
                    Button(word) { open(page) }.buttonStyle(.bordered)
                }
            case nil:
                EmptyView()
            }
        }
    }
}

/// Work that failed, with the way to have it done once more.
private struct ServerFailureRow: View {
    let failure: ServerFailure
    let clock: ServerClock
    let watch: ServerWatch
    let rights: AccountPermissions

    var body: some View {
        let trying = watch.isTrying(failure)
        ServerBand(calls: true) {
            ServerLines(title: failure.reason, failure.about(clock))
            if rights.runsJobs {
                Button(trying ? "Trying again…" : "Try again") { watch.tryAgain(failure) }
                    .buttonStyle(.bordered)
                    .disabled(trying)
            }
        }
    }
}

/// Somebody who watches something, with the way to stop them.
private struct ServerViewerRow: View {
    let viewer: ServerViewer
    let watch: ServerWatch
    let rights: AccountPermissions
    let pictures: Bool
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        HStack(alignment: .top, spacing: 14) {
            if pictures, !textSize.isAccessibilitySize, let images = store?.images {
                BrowseArtwork(key: viewer.backdrop.map { BrowseImageKey(iid: $0, category: .backdrop) }, images: images, width: 104)
                    .frame(width: 104, height: 58.5)
            }
            VStack(alignment: .leading, spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    ServerLines(title: viewer.title, viewer.who)
                    Text(viewer.plays)
                        .font(.footnote)
                        .foregroundStyle(viewer.converted ? SettingsPalette.accent : SettingsPalette.muted)
                    ServerLines(viewer.why)
                    if let share = viewer.share { ServerProgress(share: share) }
                    ServerLines(viewer.place)
                }
                .accessibilityElement(children: .combine)
                if viewer.key != nil, rights.runsJobs {
                    let stopping = watch.isStopping(viewer)
                    ServerStopButton(title: stopping ? "Stopping…" : "Stop",
                                     about: "\(stopping ? "Stopping" : "Stop") \(viewer.title) for \(viewer.user)") {
                        watch.ask(toStop: viewer)
                    }
                    .disabled(stopping)
                }
            }
        }
        .padding(.vertical, 6)
        .settingsRow()
    }
}

/// A scan that is going on, with what can be done about it.
private struct ServerScanRow: View {
    let library: ServerLibrary
    let watch: ServerWatch
    let rights: AccountPermissions
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let buttons = textSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 10))
            : AnyLayout(HStackLayout(spacing: 10))
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 3) {
                ServerLines(title: library.name, library.scan?.status)
                if let share = library.scan?.share { ServerProgress(share: share) }
                ServerLines(library.looksAt)
            }
            .accessibilityElement(children: .combine)
            let ordered = watch.isOrdered(library)
            if rights.allows("libraries:scan") {
                buttons {
                    ForEach(library.scan?.orders ?? [], id: \.self) { order in
                        if order == .stop {
                            ServerStopButton(title: order.word, about: order.about(library)) { watch.order(order, for: library) }
                        } else {
                            Button(order.word) { watch.order(order, for: library) }
                                .buttonStyle(.bordered)
                                .accessibilityLabel(order.about(library))
                        }
                    }
                    .disabled(ordered)
                    if ordered { ProgressView() }
                }
            }
        }
        .padding(.vertical, 6)
        .settingsRow()
    }
}

/// Red stops something. `about` says what, since there can be many of these buttons.
private struct ServerStopButton: View {
    let title: String
    let about: String
    let stop: @MainActor () -> Void

    var body: some View {
        Button(title, role: .destructive) { stop() }
            .buttonStyle(.bordered)
            .tint(SettingsPalette.error)
            .accessibilityLabel(about)
    }
}

/// Something that stands out, with a sign beside it because a colour alone says nothing to some.
private struct ServerBand<Content: View>: View {
    let calls: Bool
    @ViewBuilder let content: Content
    @ScaledMetric(relativeTo: .body) private var signWidth: CGFloat = 26

    var body: some View {
        let ink = calls ? ServerInk.calls : SettingsPalette.muted
        HStack(alignment: .firstTextBaseline, spacing: 14) {
            Image(systemName: calls ? "exclamationmark.triangle" : "info.circle")
                .foregroundStyle(ink)
                .frame(width: signWidth)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 8) { content }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .listRowBackground(ink.opacity(0.1))
        .listRowSeparatorTint(SettingsPalette.line)
    }
}

/// Lines that VoiceOver reads in one go. Those that are not there leave no gap.
private struct ServerLines: View {
    var title: String?
    let lines: [String]

    init(title: String? = nil, _ lines: String?...) {
        self.title = title
        self.lines = lines.compactMap { $0 }.filter { !$0.isEmpty }
    }

    var body: some View {
        if title != nil || !lines.isEmpty {
            VStack(alignment: .leading, spacing: 3) {
                if let title {
                    Text(title)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(SettingsPalette.text)
                }
                ForEach(lines, id: \.self) { line in
                    Text(line)
                        .font(.footnote)
                        .foregroundStyle(SettingsPalette.muted)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .combine)
        }
    }
}

/// Why there is nothing to show, or that an answer is on its way.
private struct ServerStatus: View {
    let why: String?

    var body: some View {
        HStack(spacing: 10) {
            if why == nil { ProgressView() }
            SettingsNote(why ?? "Asking the server")
        }
        .settingsRow()
    }
}

/// The words beside it say the same.
private struct ServerProgress: View {
    let share: Double

    var body: some View {
        ProgressView(value: share)
            .tint(SettingsPalette.accent)
            .padding(.vertical, 3)
            .accessibilityHidden(true)
    }
}

/// Work in one line. At a large text size, the numbers go below its name by themselves.
private struct ServerWorkLine: ViewModifier {
    func body(content: Content) -> some View {
        content
            .font(.footnote)
            .foregroundStyle(SettingsPalette.text)
            .settingsRow()
    }
}

/// A row with a name that stays the same from answer to answer and never appears twice.
private struct ServerRow<Value>: Identifiable {
    let id: String
    let value: Value

    static func all(_ values: [Value], name: (Value) -> String) -> [ServerRow<Value>] {
        var seen: [String: Int] = [:]
        var rows: [ServerRow<Value>] = []
        for value in values {
            let key = name(value)
            let times = seen[key, default: 0] + 1
            seen[key] = times
            rows.append(ServerRow(id: "\(key)#\(times)", value: value))
        }
        return rows
    }
}
