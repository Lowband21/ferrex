import SwiftUI
import UIKit

/// The sort and filter editor (Android `PhoneBrowseQueryEditor`). Edits stage
/// a draft; only Apply asks the server. Controls the server does not advertise
/// stay visible, disabled, with the reason. Incomplete text blocks Apply and
/// never becomes a query.
struct LibraryQueryEditor: View {
    let model: LibraryBrowseModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let controls = model.controls
        NavigationStack {
            List {
                sortSection(controls)
                filterSection(.contentRatings, controls, note: "Match any selected parental rating") {
                    choiceGrid(LibraryBrowseQuery.parentalRatingChoices, selected: controls.draft.contentRatings,
                               toggle: model.toggleContentRating)
                }
                filterSection(.genres, controls) {
                    choiceGrid(controls.genreChoices.map(\.rawValue),
                               selected: Set(controls.genreChoices.filter { controls.draft.genres.contains($0.queryName) }.map(\.rawValue))) {
                        if let genre = BrowseGenre(rawValue: $0) { model.toggleGenre(genre) }
                    }
                }
                filterSection(.year, controls) {
                    rangeRow(.yearMin, .yearMax, keyboard: .numberPad)
                }
                filterSection(.rating, controls, note: "0.0 to 10.0") {
                    rangeRow(.ratingMin, .ratingMax, keyboard: .decimalPad)
                }
                filterSection(.resolution, controls, note: "Pixel heights, for example 1080 to 2160") {
                    rangeRow(.resolutionMin, .resolutionMax, keyboard: .numberPad)
                }
                filterSection(.watchStatus, controls) { watchRows(controls) }
                filterSection(.search, controls) {
                    BrowseEditorField(model: model, field: .search, prompt: "Title or overview", keyboard: .default)
                }
                Section {
                    Button(role: .destructive) { model.clearFilters() } label: {
                        Label("Clear filters", systemImage: "xmark.circle")
                    }
                    .disabled(controls.draft.activeFilterCount == 0 && controls.selection.inputs == nil)
                    .listRowBackground(Color.clear)
                    if let error = controls.error {
                        Text(error)
                            .font(.footnote)
                            .foregroundStyle(BrowsePalette.error)
                            .listRowBackground(Color.clear)
                    }
                }
            }
            .listStyle(.plain)
            .listBackToTop()
            .scrollContentBackground(.hidden)
            .scrollDismissesKeyboard(.interactively)
            .background(BrowsePalette.canvas)
            .navigationTitle("Sort and filter")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    // The sheet's dismissal drops the draft.
                    Button { dismiss() } label: { Image(systemName: "xmark") }
                        .accessibilityLabel("Cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button {
                        Task {
                            await model.apply()
                            let after = model.controls
                            if after.error == nil, !after.loading, !after.draftDiffers { dismiss() }
                        }
                    } label: {
                        Text(controls.loading ? "Applying…" : "Apply").fontWeight(.semibold)
                    }
                    .disabled(!controls.canApply)
                }
            }
        }
    }

    @ViewBuilder
    private func sortSection(_ controls: LibraryBrowseControlsState) -> some View {
        let kind = controls.library?.kind
        Section {
            ForEach(BrowseSortField.phoneOrder.filter { field in kind.map { field.visible(for: $0) } ?? false },
                    id: \.self) { field in
                let chosen = controls.draft.sort == field
                let reason = controls.unavailableReason(field)
                Button { model.selectSortField(field) } label: {
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(field.label)
                                .foregroundStyle(chosen ? BrowsePalette.accent : BrowsePalette.text)
                            if let reason {
                                Text(reason).font(.caption).foregroundStyle(BrowsePalette.muted)
                            }
                        }
                        Spacer()
                        if chosen { Image(systemName: "checkmark").foregroundStyle(BrowsePalette.accent) }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(reason != nil)
                .listRowBackground(Color.clear)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(chosen ? [.isButton, .isSelected] : .isButton)
            }
            HStack(spacing: 0) {
                ForEach(BrowseSortDirection.allCases, id: \.self) { direction in
                    let chosen = controls.draft.direction == direction
                    Button { model.stageSort(controls.draft.sort, direction) } label: {
                        Label(controls.draft.sort.directionLabel(direction),
                              systemImage: direction == .ascending ? "arrow.up" : "arrow.down")
                            .font(.subheadline)
                            .foregroundStyle(chosen ? BrowsePalette.accent : BrowsePalette.muted)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .overlay(alignment: .bottom) {
                                Rectangle().fill(BrowsePalette.accent).frame(height: 2).opacity(chosen ? 1 : 0)
                            }
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(controls.unavailableReason(controls.draft.sort) != nil)
                    .accessibilityAddTraits(chosen ? [.isButton, .isSelected] : .isButton)
                }
            }
            .listRowBackground(Color.clear)
        } header: {
            BrowseEditorHeader(title: "Sort")
        }
    }

    private func filterSection<Content: View>(_ field: BrowseFilterField, _ controls: LibraryBrowseControlsState,
                                              note: String? = nil,
                                              @ViewBuilder content: () -> Content) -> some View {
        let reason = controls.unavailableReason(field)
        return Section {
            content()
                .disabled(reason != nil)
                .listRowBackground(Color.clear)
        } header: {
            BrowseEditorHeader(title: field.title)
        } footer: {
            if let text = reason ?? note {
                Text(text).font(.caption).foregroundStyle(BrowsePalette.muted)
            }
        }
    }

    private func choiceGrid(_ choices: [String], selected: Set<String>, toggle: @escaping (String) -> Void) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 132), spacing: 8, alignment: .leading)],
                  alignment: .leading, spacing: 4) {
            ForEach(choices, id: \.self) { label in
                let on = selected.contains(label)
                Button { toggle(label) } label: {
                    HStack(spacing: 6) {
                        Image(systemName: on ? "checkmark.circle.fill" : "circle")
                        Text(label).lineLimit(1)
                    }
                    .font(.subheadline)
                    .foregroundStyle(on ? BrowsePalette.accent : BrowsePalette.text)
                    .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
            }
        }
    }

    private func rangeRow(_ minField: BrowseInputField, _ maxField: BrowseInputField,
                          keyboard: UIKeyboardType) -> some View {
        HStack(alignment: .top, spacing: 16) {
            BrowseEditorField(model: model, field: minField, prompt: "From", keyboard: keyboard)
            BrowseEditorField(model: model, field: maxField, prompt: "To", keyboard: keyboard)
        }
    }

    @ViewBuilder
    private func watchRows(_ controls: LibraryBrowseControlsState) -> some View {
        let inputs = controls.inputs
        ForEach(BrowseWatchChoice.allCases, id: \.self) { choice in
            let chosen = inputs.watch == choice
            Button { model.selectWatch(choice) } label: {
                HStack {
                    Text(choice.label).foregroundStyle(chosen ? BrowsePalette.accent : BrowsePalette.text)
                    Spacer()
                    if chosen { Image(systemName: "checkmark").foregroundStyle(BrowsePalette.accent) }
                }
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(chosen ? [.isButton, .isSelected] : .isButton)
        }
        if inputs.watch == .recentlyWatched {
            BrowseEditorField(model: model, field: .recentDays, prompt: "Days", keyboard: .numberPad)
        }
    }
}

/// A section title in the editor, read as a heading.
struct BrowseEditorHeader: View {
    let title: String

    var body: some View {
        Text(title)
            .font(.footnote.weight(.semibold))
            .foregroundStyle(BrowsePalette.muted)
            .textCase(nil)
            .accessibilityAddTraits(.isHeader)
    }
}

/// One editor text field over the model's raw buffer, with its validation message.
struct BrowseEditorField: View {
    let model: LibraryBrowseModel
    let field: BrowseInputField
    let prompt: String
    let keyboard: UIKeyboardType

    var body: some View {
        let model = self.model
        let field = self.field
        let message = model.controls.inputErrors.first { $0.field == field }?.message
        VStack(alignment: .leading, spacing: 2) {
            TextField(prompt, text: Binding(
                get: { MainActor.assumeIsolated { model.controls.inputs.value(field) } },
                set: { value in MainActor.assumeIsolated { model.editInput(field, value) } }))
                .keyboardType(keyboard)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .textFieldStyle(.plain)
                .foregroundStyle(BrowsePalette.text)
                .padding(.vertical, 6)
                .overlay(alignment: .bottom) {
                    Rectangle().fill(message == nil ? BrowsePalette.line : BrowsePalette.error).frame(height: 1)
                }
                // The typed text stays the field's value; an error joins its label.
                .accessibilityLabel("\(field.group.title), \(prompt)" + (message.map { ", error: \($0)" } ?? ""))
            if let message {
                Text(message)
                    .font(.caption)
                    .foregroundStyle(BrowsePalette.error)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityHidden(true)
            }
        }
        .onChange(of: message) { _, message in
            if let message { AccessibilityNotification.Announcement(message).post() }
        }
    }
}
