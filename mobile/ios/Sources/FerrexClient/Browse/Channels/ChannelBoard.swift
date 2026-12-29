import SwiftUI
import FerrexDesign
import FerrexFoundation
import FerrexConnectFfi

/// A forecast expires as a unit. A confirmed turn and the current saved
/// position stay usable independently of forecast refreshes.
struct GuideProgramme {
    let current: ChannelRow?
    let next: [ChannelRow]
    let forecast: [ChannelRow]
    let previewFirst: Bool
    let needsForecast: Bool

    init(_ choice: ChannelSelection, at now: ContinuousClock.Instant) {
        let personal = choice.detail.card.kind == .personal
        let needs = personal && (choice.forecast == nil || !choice.isFresh(at: now))
        var fixed = choice.upcoming
        var possible = needs ? [] : Array(choice.rows.dropFirst(choice.committedCount))
        if let current = choice.current {
            self.current = current
            previewFirst = false
        } else if choice.programme == nil, let first = fixed.first {
            current = first
            fixed.removeFirst()
            previewFirst = false
        } else if fixed.isEmpty && choice.programme?.incomplete != true &&
                    choice.programme?.session.phase != .needsAttention, let first = possible.first {
            current = first
            possible.removeFirst()
            previewFirst = true
        } else {
            current = nil
            previewFirst = false
        }
        next = fixed
        forecast = possible
        needsForecast = needs
    }
}

struct ChannelBoard: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let selection: ChannelSelection
    let navigator: PhoneShellBrowseNavigator
    let busy: Bool
    let message: String?
    let back: () -> Void
    let edit: () -> Void
    let refresh: () -> Void
    @Environment(\.dynamicTypeSize) private var type
    @Environment(ChannelGuideArt.self) private var art: ChannelGuideArt?
    @State private var coverEditor = false
    @State private var now = ContinuousClock.now
    @State private var changingOrder = false
    @State private var supplement: GuideSupplement?

    private var card: ChannelCard { selection.detail.card }
    private var access: SharingAccess? { directory.access[card.id] }
    private var shared: Bool { access?.progress == .shared }
    private var isOwner: Bool { access?.isOwner != false }
    private var display: GuideProgramme { GuideProgramme(selection, at: now) }
    private var session: ChannelSessionView? { selection.programme?.session }
    private var active: Bool { directory.mode?.active == card.id }

    var body: some View {
        PageScrollView {
            LazyVStack(alignment: .leading, spacing: 22) {
                header
                spotlight
                if !shared, !selection.editable.isEmpty, let mode = directory.mode, mode.active == nil || mode.onThisDevice {
                    Button("Edit upcoming", systemImage: "list.number") { changingOrder = true }
                        .frame(minHeight: 44).disabled(busy)
                }
                if directory.client.extras().activity || card.kind == .personal && directory.client.extras().episodes {
                    ViewThatFits(in: .horizontal) {
                        HStack { links }
                        VStack(alignment: .leading) { links }
                    }.buttonStyle(.bordered).controlSize(.large).disabled(busy)
                }
                if !shared { programme }
                settings
            }
            .frame(maxWidth: 740, alignment: .leading)
            .padding(20)
            .frame(maxWidth: .infinity)
        }
        .sheet(isPresented: $coverEditor, onDismiss: { art?.editing = false }) {
            if let art {
                ChannelArtEditor(features: features, directory: directory, selection: selection, art: art)
            }
        }
        .sheet(item: $supplement) { kind in
            ChannelSupplement(kind: kind, features: features, directory: directory, card: card)
        }
        .sheet(isPresented: $changingOrder) {
            EditUpcoming(features: features, directory: directory, selection: selection, refresh: refresh)
        }
        .accessibilityAction(.escape) { back() }
        .ferrexFeedback(feedback)
        .task(id: selection.validUntil) {
            now = .now
            guard let deadline = selection.validUntil, deadline > now else { return }
            do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return }
            guard !Task.isCancelled else { return }
            now = .now
        }
    }

    @ViewBuilder private var links: some View {
        if directory.client.extras().activity {
            Button("Recent activity", systemImage: "clock.arrow.circlepath") { supplement = .activity }
        }
        if directory.client.extras().episodes && card.kind == .personal {
            Button("Included episodes", systemImage: "list.bullet.rectangle") { supplement = .episodes }
        }
    }

    private var feedback: [FerrexFeedback] {
        var reports: [FerrexFeedback] = []
        if let message {
            reports.append(FerrexFeedback(card.title, message, kind: .warningToast, action: FerrexStatusAction("Refresh") {
                if !busy { refresh() }
            }))
        }
        if !shared, session?.definitionRevision != nil && session?.definitionRevision != card.revision {
            reports.append(FerrexFeedback(changeNotice, kind: .warningToast))
        }
        return reports
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Button("Channels", systemImage: "chevron.left", action: back).frame(minHeight: 44)
                Spacer()
                if busy { ProgressView() }
                Button("Refresh", systemImage: "arrow.clockwise", action: refresh)
                    .labelStyle(.iconOnly).frame(width: 44, height: 44).disabled(busy)
            }
            HStack(spacing: 14) {
                if !type.isAccessibilitySize { GuideCover(card: card, visit: directory.visit, width: 84) }
                VStack(alignment: .leading, spacing: 5) {
                    Text(card.kindText).font(.subheadline).foregroundStyle(GuideInk.accent)
                    Text(card.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    if active && !shared {
                        Text(directory.mode?.onThisDevice == true ? "Selected here" : "Selected on another device")
                            .font(.caption).foregroundStyle(GuideInk.quiet)
                    }
                }
            }
        }
    }

    private var spotlight: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(headline).font(.headline).foregroundStyle(GuideInk.accent).accessibilityAddTraits(.isHeader)
            if shared {
                if let place = access?.bookmark {
                    Text(place.title).font(.title3.bold())
                    ChannelProgress(position: place.position, duration: nil)
                }
            } else if let current = display.current {
                ProgrammeLine(row: current, number: 1, prominent: true) {
                    show(current, preview: display.previewFirst)
                }
            } else {
                Text(emptyHint).foregroundStyle(GuideInk.quiet)
            }
            if !shared, let programme = selection.programme, card.kind == .personal, selection.current?.route != nil {
                Text(programme.independent ? "Independent" : "Library history")
                    .font(.caption).foregroundStyle(GuideInk.quiet)
            }
            GuidePlaybackControls(features: features, directory: directory, selection: selection,
                                  navigator: navigator, busy: busy, refresh: refresh)
            if !shared && session?.phase == .needsAttention && display.current != nil {
                Text("This programme needs attention. Refresh to check its availability.").font(.callout)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(18).background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 16))
    }

    private var changeNotice: String {
        if card.kind == .personal { return "Your schedule has changed. The current turn stays in place." }
        if directory.mode?.active != nil {
            return "Exit the selected channel to start the updated lineup. Your current order is saved."
        }
        if session?.phase == .exhausted { return "Your next run will use the updated lineup." }
        return "The saved lineup has changed. This session keeps the order you started with."
    }

    private var headline: String {
        if shared { return "Shared progress" }
        if display.current != nil {
            if display.previewFirst { return "First up · Preview" }
            return selection.current == nil || selection.programme?.canMoveFirst == true ? "First up" : "Current programme"
        }
        switch session?.phase {
        case .waiting: return "Waiting for new episodes"
        case .exhausted: return "Lineup finished"
        case .needsAttention: return "Needs attention"
        default: return display.needsForecast ? "Refresh the preview" : "Nothing queued yet"
        }
    }

    private var emptyHint: String {
        if session?.phase == .exhausted { return "You reached the end of this lineup." }
        if session?.phase == .needsAttention { return "Refresh to check the titles this channel can play." }
        if display.needsForecast { return "Refresh for a new preview of upcoming turns." }
        if card.kind == .personal && !isOwner { return "New episodes join automatically." }
        return card.kind == .personal ? "New episodes join automatically. Edit sources to add more to watch." :
            "There are no playable titles in this lineup."
    }

    @ViewBuilder private var programme: some View {
        if !display.next.isEmpty {
            Text("Up next")
                .font(.title3.bold()).accessibilityAddTraits(.isHeader)
            rows(display.next, preview: false)
        }
        if display.needsForecast {
            Button("Refresh preview", systemImage: "arrow.clockwise", action: refresh).disabled(busy)
        } else if display.previewFirst && display.forecast.isEmpty {
            Text("Preview · What you watch can change this order.").font(.callout).foregroundStyle(GuideInk.quiet)
        } else if !display.forecast.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text("Upcoming turns").font(.title3.bold()).accessibilityAddTraits(.isHeader)
                Text("Preview · What you watch can change this order.").font(.callout).foregroundStyle(GuideInk.quiet)
            }
            rows(display.forecast, preview: true)
            if selection.forecast?.more == true {
                Text("More turns will appear as you watch.").font(.callout).foregroundStyle(GuideInk.quiet)
            }
        }
    }

    private func rows(_ titles: [ChannelRow], preview: Bool) -> some View {
        ForEach(Array(titles.enumerated()), id: \.element.id) { index, row in
            VStack(spacing: 14) {
                ProgrammeLine(row: row, number: index + 1) { show(row, preview: preview) }
                Divider()
            }
        }
    }

    private func show(_ row: ChannelRow, preview: Bool) {
        guard !busy, let route = row.route, let title = row.title, features.session == directory.session else { return }
        guard !preview || selection.isFresh(at: .now) else {
            now = .now
            return
        }
        navigator.openDetail(route, title: title, caller: navigator.caller, leaving: nil)
    }

    private var settings: some View {
        VStack(alignment: .leading, spacing: 10) {
            if isOwner {
                VisibilityButton(features: features, session: directory.session, item: .channel(card.id),
                                 title: card.title, current: access?.visibility, changed: refresh)
                    .disabled(busy)
            } else if let access {
                Label("\(access.visibility.name) · View only", systemImage: "person.2")
                    .font(.callout).foregroundStyle(GuideInk.quiet)
            }
            if let schedule = selection.detail.schedule {
                Text("Schedule").font(.headline).accessibilityAddTraits(.isHeader)
                Text(schedule.subtitle).foregroundStyle(GuideInk.quiet)
                if !schedule.sources.isEmpty {
                    GuideScheduleSources(features: features, directory: directory, sources: schedule.sources)
                        .id("\(directory.visit)-\(card.id)-\(card.revision)")
                }
                if isOwner, card.following, schedule.sources.contains(where: { $0.kind == .series && $0.progress == .ordinary }) {
                    Text("To stop following a series, edit the sources. Remove each copy that uses library history and save.").font(.callout).foregroundStyle(GuideInk.quiet)
                }
                if isOwner {
                    Button("Edit sources & schedule", systemImage: "slider.horizontal.3", action: edit).disabled(busy)
                }
            } else if isOwner && (selection.detail.lineup != nil || selection.savedSource != nil) {
                Button("Edit saved lineup", systemImage: "slider.horizontal.3", action: edit).disabled(busy)
            } else {
                Label("This channel uses saved programming. Its source settings are read-only here.",
                      systemImage: "lock").font(.callout).foregroundStyle(GuideInk.quiet)
            }
            if isOwner, !card.archived, !card.unavailable, let art, art.visit == directory.visit, art.service != nil {
                Button("Edit artwork", systemImage: "photo.on.rectangle.angled") {
                    art.editing = true
                    coverEditor = true
                }.disabled(busy)
            }
        }
        .buttonStyle(.bordered)
        .controlSize(.large)
    }
}

private struct GuideScheduleSources: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let sources: [ScheduleSource]
    @State private var expanded = false
    @State private var names: [String: String]?

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 12) {
                if names == nil { ProgressView("Loading names…") }
                ForEach(Array(sources.enumerated()), id: \.element.sourceId) { index, source in
                    let kind = source.kind == .series ? "Series" : "Collection"
                    let fallback = names == nil ? kind : "\(kind) · Name unavailable"
                    VStack(alignment: .leading, spacing: 4) {
                        Text("\(index + 1). \(names?[source.sourceId] ?? fallback)").font(.headline)
                        if source.kind == .collection {
                            Text("Switch series \(source.rotation.channelLabel.lowercased())")
                        }
                        Text(source.progress == .ordinary ? "Library history" : "Independent")
                        Text(source.repeatWhenCaughtUp ? "Repeat when caught up" : "Wait for new episodes")
                    }
                    .font(.subheadline)
                    .accessibilityElement(children: .combine)
                }
            }
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
        } label: {
            Label("Sources & progress", systemImage: "list.bullet")
                .frame(minHeight: 44)
        }
        .task(id: expanded) {
            names = nil
            guard expanded else { return }
            let result = await features.scheduleNames(sources, in: directory)
            guard !Task.isCancelled, expanded, features.session == directory.session else { return }
            names = result
        }
    }
}

extension ChannelSchedule {
    var subtitle: String {
        let order = shuffle ? "Shuffled rounds" : "In order"
        if let episodes { return "\(order) · \(episodes) \(episodes == 1 ? "episode" : "episodes") per turn" }
        if let timeMs { return "\(order) · About \(GuideInk.time(timeMs)) per turn" }
        return "\(order) · One title per turn"
    }
}
