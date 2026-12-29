import SwiftUI
import FerrexDesign
import FerrexConnectFfi

/// The same small confirmation surface handles Save from a library,
/// changes on a members screen and Add to collection in detail.
struct CollectionSaveSheet: View {
    let features: LiveFeatureData
    @State private var editor: CollectionEditor
    @Environment(\.dismiss) private var dismiss

    init(target: CollectionSaveTarget, features: LiveFeatureData) {
        self.features = features
        _editor = State(initialValue: CollectionEditor(target, features: features))
    }

    var body: some View {
        NavigationStack {
            FerrexForm {
                if features.session != editor.target.session {
                    Text("This session has changed.")
                } else if let submission = editor.submission {
                    CollectionResult(submission: submission, features: features)
                } else {
                    fields
                }
            }
            .listBackToTop()
            .ferrexPageTitle("Save to collection")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(editor.submission == nil ? "Cancel" : "Done") { dismiss() }
                }
            }
            .overlay { if editor.loading { ProgressView("Checking collection…").padding().background(.regularMaterial) } }
            .ferrexFeedback(editor.submission?.saveProblem ?? (editor.problem ?? editor.validation).map {
                FerrexFeedback("Save to collection", $0)
            })
            .task { await editor.load() }
        }
    }

    @ViewBuilder private var fields: some View {
        @Bindable var model = editor
        Group {
            if let preview = editor.preview {
                Text("Save all \(preview.count()) matching titles in library order.")
                if !editor.destinations.isEmpty {
                    Button("New collection") { Task { await editor.select(nil) } }
                }
            }
            if !editor.destinations.isEmpty {
                Section(editor.preview == nil ? "Select a collection" : "Replace a saved query") {
                    ForEach(editor.destinations, id: \.id) { header in
                        Button {
                            Task { await editor.select(header) }
                        } label: {
                            HStack {
                                Text(header.title)
                                if editor.selection == header { Image(systemName: "checkmark") }
                            }
                        }
                    }
                }
            }
            if editor.ready || editor.loading {
                if editor.addition == nil {
                    TextField("Collection name", text: $model.name)
                }
                if case .edit = editor.target.intent, let original = editor.original {
                    order(original)
                }
                Button {
                    Task { await editor.save() }
                } label: {
                    Text(editor.preview != nil && editor.selection != nil ? "Replace saved query" : "Save")
                }
                .disabled(!editor.ready || editor.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .disabled(editor.loading)
    }

    @ViewBuilder private func order(_ base: CollectionEditBaseHandle) -> some View {
        Section("Members") {
            ForEach(Array(editor.rows.enumerated()), id: \.element.key) { index, row in
                HStack {
                    Text(row.title ?? (row.restricted ? "Restricted title" : "Unavailable title"))
                        .strikethrough(editor.removed.contains(row.key))
                    Spacer()
                    if editor.removed.isEmpty, base.count() <= 100, index > 0 {
                        Button("Move up") { editor.earlier(index) }
                            .buttonStyle(.borderless)
                    }
                    if editor.moves.isEmpty {
                        Button(editor.removed.contains(row.key) ? "Undo" : "Remove") { editor.toggle(row.key) }
                            .buttonStyle(.borderless)
                    }
                }
            }
            if editor.offset >= 100 { Button("Previous") { editor.show(offset: editor.offset - 100) } }
            if editor.offset + 100 < base.count() { Button("Next") { editor.show(offset: editor.offset + 100) } }
        }
    }
}

extension CollectionSubmission {
    @MainActor var saveProblem: FerrexFeedback? {
        guard failed else { return nil }
        return FerrexFeedback("No confirmation received",
                              "Check this operation again before making more changes.",
                              subject: command.operation)
    }
}

struct CollectionResult: View {
    let submission: CollectionSubmission
    let features: LiveFeatureData
    @State private var confirm = false

    var body: some View {
        Group {
            switch submission.result {
            case nil:
                check("Retry this save")
            case .pending, .unresolved:
                Text(submission.result == .pending ? "Waiting for confirmation." : "The outcome is unknown.")
                check("Check status")
                if submission.result == .unresolved, submission.canResolve {
                    Button(submission.isBuilder ? "Retry original save…" : "Resolve save…") { confirm = true }
                        .confirmationDialog(submission.isBuilder
                                            ? "Send the same collection again? If already saved, the server returns its receipt."
                                            : "The server may apply the original save or reject it.", isPresented: $confirm,
                                            titleVisibility: .visible) {
                            Button(submission.isBuilder ? "Retry original save" : "Resolve original save") {
                                Task { await submission.update(using: features, resolve: true) }
                            }
                        }
                }
            case .committed(let available):
                Text(available ? "Collection saved." : "Saved. This collection is no longer available.")
            case .conflict:
                Text("The collection changed. Reload it and review your edits before saving again.")
            }
        }
        .disabled(submission.busy)
    }

    private func check(_ label: String) -> some View {
        Button { Task { await submission.update(using: features) } } label: {
            HStack {
                Text(label)
                ProgressView().opacity(submission.busy ? 1 : 0)
                    .accessibilityHidden(!submission.busy).accessibilityLabel("Checking save")
            }
        }
    }
}

struct OutstandingSaves: View {
    let features: LiveFeatureData
    let saves: [CollectionSubmission]

    var body: some View {
        if !saves.isEmpty {
            Section("Pending saves") {
                ForEach(saves, id: \.command.operation) { save in
                    DisclosureGroup(save.isBuilder ? "Collection from draft" : "Save \(save.command.operation.prefix(8))") {
                        CollectionResult(submission: save, features: features)
                    }
                }
            }
            .listRowBackground(ShellPalette.bar)
        }
    }
}
