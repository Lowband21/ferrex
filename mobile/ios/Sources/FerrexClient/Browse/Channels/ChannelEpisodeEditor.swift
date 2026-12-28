import SwiftUI
import FerrexConnectFfi

extension ChannelEpisodeRange {
    var descriptionForGuide: String {
        guard let first, let last else { return "Season \(season)" }
        if first == last { return "S\(season) · E\(first)" }
        return "S\(season) · E\(first)–E\(last)"
    }

    static func window(season: String, first: String, last: String) -> Self? {
        func number(_ text: String) -> UInt16? {
            guard text.allSatisfy({ $0.isASCII && $0.isNumber }) else { return nil }
            return UInt16(text)
        }
        guard let index = number(season.trimmingCharacters(in: .whitespaces)) else { return nil }
        let start = first.trimmingCharacters(in: .whitespaces)
        let end = last.trimmingCharacters(in: .whitespaces)
        if start.isEmpty && end.isEmpty { return Self(season: index, first: nil, last: nil) }
        guard let a = number(start), let b = number(end.isEmpty ? start : end), b >= a else { return nil }
        return Self(season: index, first: a, last: b)
    }
}

struct EpisodeSummary: View {
    let choice: ChannelSeriesChoice

    private var label: String {
        guard let ranges = choice.ranges else { return "All episodes" }
        return ranges.isEmpty ? "Skip this series" : ranges.map(\.descriptionForGuide).joined(separator: "   ·   ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(choice.title ?? "Unavailable series").font(.headline)
            if choice.series != nil { Text(label).font(.callout).foregroundStyle(GuideInk.quiet) }
        }.padding(.vertical, 5).accessibilityElement(children: .combine)
    }
}

struct EpisodeTarget: Identifiable {
    let choice: ChannelSeriesChoice
    var id: String { choice.key }
}

private enum EpisodeScope: String, CaseIterable {
    case all = "All episodes"
    case included = "Choose seasons or episodes"
    case skip = "Skip this series"
}

/// The draft can be abandoned without touching the review. A range belongs
/// to a series, including when multiple collections contain the same show.
struct ChannelEpisodeEditor: View {
    let choice: ChannelSeriesChoice
    let wasEdited: Bool
    let apply: (ChannelEpisodeEdit?) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var ranges: [ChannelEpisodeRange]
    @State private var scope: EpisodeScope
    @State private var season = ""
    @State private var first = ""
    @State private var last = ""

    init(choice: ChannelSeriesChoice, wasEdited: Bool, apply: @escaping (ChannelEpisodeEdit?) -> Void) {
        self.choice = choice
        self.wasEdited = wasEdited
        self.apply = apply
        _ranges = State(initialValue: choice.ranges ?? [])
        _scope = State(initialValue: choice.ranges.map { $0.isEmpty ? .skip : .included } ?? .all)
    }

    private var pending: Bool {
        scope == .included && (!season.isEmpty || !first.isEmpty || !last.isEmpty)
    }
    private var window: ChannelEpisodeRange? {
        ChannelEpisodeRange.window(season: season, first: first, last: last)
    }
    private var proposed: [ChannelEpisodeRange]? {
        window.flatMap { normalizedEpisodeRanges(ranges: ranges + [$0]) }
    }
    private var selection: [ChannelEpisodeRange]? {
        switch scope {
        case .all: nil
        case .included: ranges
        case .skip: []
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(choice.title ?? "Series").font(.title3.bold())
                    Picker("Include", selection: $scope) {
                        ForEach(EpisodeScope.allCases, id: \.self) { option in
                            Text(option.rawValue).tag(option)
                        }
                    }.pickerStyle(.inline).labelsHidden()
                } footer: {
                    Text("Applies everywhere this series uses independent watch history in this channel. The current turn stays in place.")
                }
                if scope == .included { included }
                if wasEdited {
                    Button("Use saved choices") { apply(nil); dismiss() }
                }
            }
            .listBackToTop()
            .scrollContentBackground(.hidden).background(ShellPalette.canvas)
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle("Choose episodes").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Preview") {
                        guard choice.editable, let series = choice.series else { return }
                        apply(ChannelEpisodeEdit(key: choice.key, series: series, revision: choice.revision, ranges: selection))
                        dismiss()
                    }.disabled(pending || (scope == .included && ranges.isEmpty) || selection == choice.ranges)
                }
            }
        }.tint(GuideInk.accent).preferredColorScheme(.dark)
    }

    @ViewBuilder private var included: some View {
        Section {
            numberField("Season", value: $season, placeholder: "Required")
            numberField("First episode", value: $first, placeholder: "Optional")
            numberField("Last episode", value: $last, placeholder: "Optional")
            Button {
                guard let proposed else { return }
                ranges = proposed
                clear()
            } label: {
                Label(window.map { "Add \($0.descriptionForGuide)" } ?? "Add to selection", systemImage: "plus.circle")
            }.disabled(proposed == nil || proposed == ranges)
            if pending { Button("Clear fields") { clear() } }
        } header: {
            Text("Add a season or range")
        } footer: {
            Text(hint)
        }
        if !ranges.isEmpty {
            Section("Included") {
                ForEach(Array(ranges.enumerated()), id: \.offset) { index, range in
                    HStack {
                        Text(range.descriptionForGuide)
                        Spacer()
                        Button("Remove", systemImage: "minus.circle", role: .destructive) {
                            if ranges.indices.contains(index) { ranges.remove(at: index) }
                        }.labelStyle(.iconOnly).buttonStyle(.borderless)
                            .frame(width: 44, height: 44).accessibilityLabel("Remove \(range.descriptionForGuide)")
                    }
                }
            }
        }
    }

    private func numberField(_ label: String, value: Binding<String>, placeholder: String) -> some View {
        LabeledContent(label) {
            TextField(placeholder, text: value).keyboardType(.numberPad).multilineTextAlignment(.trailing)
                .accessibilityLabel(label)
        }
    }

    private var hint: String {
        if !pending { return "For a whole season, leave both episodes blank. For one episode, enter only the first. Use season 0 for specials." }
        guard window != nil else { return "Enter a season and check that the last episode comes after or matches the first." }
        if proposed == nil { return "Remove a range before adding another." }
        if proposed == ranges { return "This selection is already included. Clear the fields to continue." }
        return "Add this selection before previewing. Overlapping ranges will be combined."
    }

    private func clear() {
        season = ""
        first = ""
        last = ""
    }
}
