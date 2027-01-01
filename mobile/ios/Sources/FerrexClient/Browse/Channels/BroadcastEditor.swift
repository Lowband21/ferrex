import SwiftUI
import FerrexDesign

/// One stable draft ID is used across retries. A failed save never discards
/// edits, and an accepted request is never automatically sent a second time.
struct BroadcastEditor: View {
    @Environment(\.dismiss) private var dismiss
    @State var draft: Broadcast.Draft
    let destinations: [Broadcast.Destination]
    let apply: @MainActor (Broadcast.Command) async throws -> Void
    @State private var saving = false
    @State private var message: String?

    static func dayNames(_ days: [Int]) -> [String] {
        let names = Calendar(identifier: .gregorian).weekdaySymbols
        return days.filter { (1...7).contains($0) }.sorted().map { names[$0 % 7] }
    }

    private var valid: Bool {
        !draft.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !saving
    }

    var body: some View {
        NavigationStack {
            Form {
                if draft.schedule.kind == "timer" && draft.rule == nil { timer }
                else {
                    Section {
                        Text(draft.title).font(.headline)
                        if draft.schedule.kind == "series" {
                            Toggle("New episodes only", isOn: Binding(
                                get: { draft.schedule.new_only == true }, set: { draft.schedule.new_only = $0 }))
                            Text("Skips reruns and airings with no reliable new-episode marker.").font(.footnote)
                        }
                        if draft.schedule.kind == "now" {
                            Text("Records to the end of the current programme, or for one hour if the guide is empty.")
                                .font(.footnote)
                        }
                    }
                }
                Section("Scheduling") {
                    Stepper("Start \(draft.options.before / 60) min early", value: $draft.options.before, in: 0...21600, step: 60)
                    Stepper("End \(draft.options.after / 60) min late", value: $draft.options.after, in: 0...21600, step: 60)
                    Stepper("Priority \(draft.options.priority)", value: $draft.options.priority, in: -100...100)
                    Text("Higher numbers win when all tuners are busy.").font(.footnote)
                    Toggle("Allow repeats", isOn: $draft.options.allow_repeats)
                }
                Section("Keep recordings") {
                    Picker("Destination", selection: $draft.options.destination) {
                        Text("Recordings").tag(String?.none)
                        ForEach(destinations.filter { $0.sources.contains(draft.source) && $0.series == draft.seriesDestination }) { row in
                            Text(row.name).tag(Optional(row.id))
                        }
                    }
                    .onChange(of: draft.seriesDestination) { _, _ in draft.options.destination = nil }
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
            .navigationTitle(draft.rule == nil ? "Schedule recording" : "Edit rule")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() }.disabled(saving) }
                ToolbarItem(placement: .confirmationAction) { Button("Save", action: save).disabled(!valid) }
            }
            .disabled(saving)
            .interactiveDismissDisabled(saving)
        }
        .tint(GuideInk.accent)
        .ferrexFeedback(message.map { FerrexFeedback("Couldn’t save recording", $0, onDismiss: { message = nil }) })
    }

    private var timer: some View {
        Section("Timer") {
            TextField("Title", text: $draft.title)
            DatePicker("Start", selection: $draft.start)
            DatePicker("End", selection: $draft.end,
                       in: draft.start.addingTimeInterval(60)...draft.start.addingTimeInterval(86400))
            Text("\(draft.minutes) minutes · Up to 24 hours").font(.footnote)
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
            catch { message = BroadcastBrowser.problem(error) }
        }
    }
}
