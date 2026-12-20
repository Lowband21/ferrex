import SwiftUI
import FerrexConnectFfi

/// Reordering acts on occurrences. Identical episodes and movies remain
/// distinct, and an authored requirement follows its entry through moves.
struct UpcomingOrder {
    let original: [ChannelRow]
    private(set) var rows: [ChannelRow]
    private var history = [[ChannelRow]]()
    init(_ rows: [ChannelRow]) {
        self.rows = rows
        original = rows
    }
    var changed: Bool { original.map(\.id) != rows.map(\.id) }
    var canUndo: Bool { !history.isEmpty }
    mutating func move(_ indices: IndexSet, to destination: Int) {
        guard !indices.isEmpty, indices.allSatisfy(rows.indices.contains), (0...rows.count).contains(destination) else { return }
        var result = rows
        result.move(fromOffsets: indices, toOffset: destination)
        if result.map(\.id) != rows.map(\.id) {
            record()
            rows = result
        }
    }
    mutating func remove(_ id: String) {
        guard let index = rows.firstIndex(where: { $0.id == id }), !rows[index].locked else { return }
        record()
        rows.remove(at: index)
    }
    mutating func undo() {
        if let previous = history.popLast() { rows = previous }
    }
    private mutating func record() {
        if history.count >= 50 { history.removeFirst() }
        history.append(rows)
    }
}

struct EditUpcoming: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let selection: ChannelSelection
    let refresh: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var order: UpcomingOrder
    @State private var reviewing = false
    @State private var submitting = false
    @State private var failed = false

    init(features: LiveFeatureData, directory: ChannelDirectory, selection: ChannelSelection, refresh: @escaping () -> Void) {
        self.features = features
        self.directory = directory
        self.selection = selection
        self.refresh = refresh
        _order = State(initialValue: UpcomingOrder(selection.editable))
    }

    var body: some View {
        NavigationStack {
            List {
                Text(selection.programme?.canMoveFirst == true ?
                     "This change applies to this session. Your saved lineup stays the same." :
                     "Only upcoming titles change. Your current programme and saved lineup stay the same.")
                    .foregroundStyle(GuideInk.quiet)
                if order.rows.isEmpty {
                    Text("No titles will follow. Playback will stop at the end of this programme.")
                }
                ForEach(Array(order.rows.enumerated()), id: \.element.id) { index, row in
                    HStack {
                        ProgrammeLine(row: row, number: index + 1)
                        if !reviewing && !row.locked {
                            Button("Remove", systemImage: "minus.circle", role: .destructive) { order.remove(row.id) }
                                .buttonStyle(.borderless).labelStyle(.iconOnly)
                                .frame(width: 44, height: 44)
                                .accessibilityLabel("Remove \(row.title ?? "title")")
                        }
                    }
                    .moveDisabled(reviewing)
                }
                .onMove { indices, destination in order.move(indices, to: destination) }
            }
            .environment(\.editMode, .constant(reviewing ? .inactive : .active))
            .navigationTitle(reviewing ? "Review lineup" : "Edit upcoming")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(reviewing ? "Edit" : "Cancel") { if reviewing { reviewing = false } else { dismiss() } }
                        .disabled(submitting || failed)
                }
                ToolbarItem(placement: .primaryAction) {
                    if !reviewing { Button("Undo", systemImage: "arrow.uturn.backward") { order.undo() }.disabled(!order.canUndo) }
                }
            }
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 10) {
                    if failed {
                        Text("This change couldn’t be confirmed. Refresh to see the current order.").font(.callout)
                        Button("Refresh channel") { dismiss(); refresh() }
                    } else {
                        if selection.programme?.canMoveFirst == true && order.rows.isEmpty {
                            Text("Keep at least one title to start this lineup.").font(.callout)
                        }
                        Button {
                            if reviewing { apply() } else { reviewing = true }
                        } label: {
                            Text(reviewing ? "Apply to session" : "Review changes").frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.borderedProminent).controlSize(.large).foregroundStyle(ShellPalette.canvas)
                        .disabled(submitting || !order.changed || (selection.programme?.canMoveFirst == true && order.rows.isEmpty))
                    }
                }.padding().background(.bar)
            }
            .disabled(submitting)
            .interactiveDismissDisabled(submitting || failed)
        }.tint(GuideInk.accent)
    }

    private func apply() {
        guard !submitting, !failed, let programme = selection.programme else { return }
        submitting = true
        let order = order.rows.map(\.id)
        Task { @MainActor in
            defer { submitting = false }
            do {
                let port = LiveChannelPlayback(features: features, directory: directory, card: selection.detail.card)
                try await port.apply(order, to: programme)
                dismiss()
                refresh()
            } catch {
                failed = true
            }
        }
    }
}
