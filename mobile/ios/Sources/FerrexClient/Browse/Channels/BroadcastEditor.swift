import SwiftUI
import FerrexDesign
import FerrexFoundation

/// One stable draft ID is used across retries. A failed save never discards
/// edits, and an accepted request is never automatically sent a second time.
struct BroadcastEditor: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.dismiss) private var dismiss
    @State private var draft: Broadcast.Draft
    @State private var advanced: Bool
    @State private var discard = false
    private let initial: Broadcast.Draft
    let destinations: [Broadcast.Destination]
    let apply: @MainActor (Broadcast.Command) async throws -> Void
    @State private var saving = false
    @State private var message: String?

    init(draft: Broadcast.Draft, destinations: [Broadcast.Destination],
         apply: @escaping @MainActor (Broadcast.Command) async throws -> Void) {
        initial = draft
        _draft = State(initialValue: draft)
        _advanced = State(initialValue: draft.rule != nil)
        self.destinations = destinations
        self.apply = apply
    }

    static func dayNames(_ days: [Int]) -> [String] {
        let names = Calendar(identifier: .gregorian).weekdaySymbols
        return days.filter { (1...7).contains($0) }.sorted().map { names[$0 % 7] }
    }

    private var title: String {
        if draft.rule != nil { return "Edit rule" }
        switch draft.schedule.kind {
        case "timer": return "Set a timer"
        case "series": return "Record series"
        case "now": return "Record now"
        default: return "Record programme"
        }
    }

    private var terms: String {
        let options = draft.options
        var lines = ["Recordings"]
        if let id = options.destination {
            lines = ["Keep in " + (destinations.first { $0.id == id }?.name ?? "unavailable library")]
        } else {
            if let count = options.keep_latest { lines.append("Latest \(count)") }
            if let days = options.keep_days { lines.append("\(days) days") }
            if options.keep_latest == nil && options.keep_days == nil { lines.append("Server retention") }
        }
        if options.before > 0 { lines.append("\(options.before / 60) min early") }
        if options.after > 0 { lines.append("\(options.after / 60) min late") }
        if options.priority != 0 { lines.append("Priority \(options.priority)") }
        if options.allow_repeats { lines.append("Repeats allowed") }
        return lines.joined(separator: " · ")
    }

    private var valid: Bool {
        !draft.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !saving
    }

    var body: some View {
        NavigationStack {
            Form {
                if typeSize.isAccessibilitySize { Text(title).font(.title3.bold()).accessibilityAddTraits(.isHeader) }
                if draft.schedule.kind == "timer" && draft.rule == nil { timer }
                else {
                    Section {
                        if let station = draft.stationName { Text(station).font(.subheadline).foregroundStyle(GuideInk.accent) }
                        Text(draft.title).font(.title3.bold())
                        if let time = draft.listing, draft.schedule.kind == "programme" {
                            let start = broadcastTime(time.start, day: true)
                            let end = broadcastEnd(start: time.start, end: time.end, inferred: time.end_inferred)
                            Text("\(start) – \(end)").font(.callout)
                        }
                        if draft.schedule.kind == "series" {
                            Toggle("New episodes only", isOn: Binding(
                                get: { draft.schedule.new_only == true }, set: { draft.schedule.new_only = $0 }))
                            Text("Skips reruns and airings with no reliable new-episode marker.").font(.footnote)
                        }
                        if draft.schedule.kind == "now", draft.rule == nil {
                            if let time = draft.listing {
                                let end = broadcastEnd(start: time.start, end: time.end, inferred: time.end_inferred)
                                Text("Now until \(end)").font(.callout)
                            } else {
                                Text("Now for one hour").font(.callout)
                            }
                            Text("Recording starts live. Earlier buffered video won’t be saved.").font(.footnote)
                        }
                    }
                }
                Section {
                    Text(terms).font(.callout).foregroundStyle(GuideInk.quiet)
                    Button {
                        advanced.toggle()
                    } label: {
                        Label(advanced ? "Fewer options" : "More options", systemImage: advanced ? "chevron.up" : "chevron.down")
                    }
                    .accessibilityHint("Timing, priority, repeats and retention")
                }
                if advanced { options }
            }
            .navigationTitle(typeSize.isAccessibilitySize ? "" : title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        if draft == initial { dismiss() }
                        else { discard = true }
                    } label: {
                        if typeSize.isAccessibilitySize { Image(systemName: "xmark") } else { Text("Cancel") }
                    }.disabled(saving).accessibilityLabel("Cancel")
                }
                ToolbarItem(placement: .confirmationAction) { Button("Save", action: save).disabled(!valid) }
            }
            .disabled(saving)
            .interactiveDismissDisabled(saving || initial != draft)
            .onChange(of: draft.seriesDestination) { _, _ in draft.options.destination = nil }
            .confirmationDialog("Discard changes?", isPresented: $discard, titleVisibility: .visible) {
                Button("Discard", role: .destructive) { dismiss() }
                Button("Keep editing", role: .cancel) {}
            }
        }
        .tint(GuideInk.accent)
        .ferrexFeedback(message.map { FerrexFeedback("Couldn’t save recording", $0, onDismiss: { message = nil }) })
    }

    @ViewBuilder private var options: some View {
        Section("Scheduling") {
            if draft.schedule.kind != "now" || draft.options.before > 0 {
                Stepper("Start \(draft.options.before / 60) min early", value: $draft.options.before, in: 0...21600, step: 60)
            }
            Stepper("End \(draft.options.after / 60) min late", value: $draft.options.after, in: 0...21600, step: 60)
            Stepper("Priority \(draft.options.priority)", value: $draft.options.priority, in: -100...100)
            Text("Extra time can overlap another booking. Higher priority wins if both need the last tuner.").font(.footnote)
            Toggle("Allow repeats", isOn: $draft.options.allow_repeats)
        }
        Section("Keep recordings") {
            Picker("Destination", selection: $draft.options.destination) {
                Text("Recordings").tag(String?.none)
                ForEach(destinations.filter { $0.sources.contains(draft.source) && $0.series == draft.seriesDestination }) { row in
                    Text(row.name).tag(Optional(row.id))
                }
            }
            if draft.options.destination == nil {
                let count = draft.options.keep_latest ?? 0
                let days = draft.options.keep_days ?? 0
                Stepper(count == 0 ? "Count · Server default" : "Keep latest \(count)",
                        value: limit($draft.options.keep_latest), in: 0...999)
                Stepper(days == 0 ? "Age · Server default" : "Keep for \(days) days",
                        value: limit($draft.options.keep_days), in: 0...3650)
                Text("People with access to the recording library can watch the finished programme. Server storage and retention limits apply.").font(.footnote)
                if draft.rule != nil {
                    Text("Changes to age and count also apply to earlier unprotected recordings from this rule.").font(.footnote)
                }
            } else {
                Text("People with access to the chosen library can watch this permanent edition. If it can’t be added, it stays protected in Recordings.")
                    .font(.footnote)
            }
        }
    }

    private var timer: some View {
        Section("Timer") {
            if let station = draft.stationName { Text(station).foregroundStyle(GuideInk.accent) }
            TextField("Title", text: $draft.title, axis: .vertical).lineLimit(1...4)
            DatePicker("Start", selection: $draft.start)
            DatePicker("End", selection: $draft.end,
                       in: draft.start.addingTimeInterval(60)...draft.start.addingTimeInterval(86400))
            if let other = otherBroadcastTime(draft.start) {
                let selected = broadcastTime(Int(draft.start.timeIntervalSince1970))
                let choice = broadcastTime(Int(other.timeIntervalSince1970))
                Text("The clock repeats. Starting at \(selected).").font(.footnote)
                Button("Start at \(choice) instead") { draft.start = other }
            }
            if let other = otherBroadcastTime(draft.end),
               (60...86400).contains(other.timeIntervalSince(draft.start)) {
                let selected = broadcastTime(Int(draft.end.timeIntervalSince1970))
                let choice = broadcastTime(Int(other.timeIntervalSince1970))
                Text("Ending at \(selected).").font(.footnote)
                Button("End at \(choice) instead") { draft.end = other }
            }
            Text("\(draft.minutes) minutes · Up to 24 hours").font(.footnote)
            Menu("Quick repeat") {
                Button("Once") { draft.days = [] }
                Button("Weekdays") { draft.days = Set(1...5) }
                Button("Every day") { draft.days = Set(1...7) }
            }
            DisclosureGroup("Repeat · \(draft.days.isEmpty ? "Once" : "\(draft.days.count) days")") {
                ForEach(1...7, id: \.self) { day in
                    Toggle(Self.dayNames([day]).first ?? "", isOn: Binding(get: { draft.days.contains(day) }, set: { value in
                        if value { draft.days.insert(day) } else { draft.days.remove(day) }
                    }))
                }
            }
            if !draft.days.isEmpty {
                Text("Repeat recordings appear as episodes under this title.").font(.footnote)
            }
            Text("Local time · \(TimeZone.current.identifier)").font(.footnote)
        }
    }

    private func limit(_ target: Binding<Int?>) -> Binding<Int> {
        Binding(get: { target.wrappedValue ?? 0 }, set: { target.wrappedValue = $0 == 0 ? nil : $0 })
    }

    private func save() {
        guard valid else { return }
        saving = true
        Task {
            defer { saving = false }
            do { try await apply(draft.command) }
            catch {
                if draft.expectedAiring != nil, case .http(409) = error as? NativeRequestError {
                    message = "The listing or schedule changed. Close this form, refresh and check the programme."
                } else { message = BroadcastBrowser.problem(error) }
            }
        }
    }
}
