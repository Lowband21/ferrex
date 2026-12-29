import SwiftUI
import FerrexConnectFfi
import FerrexDesign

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
    var removed: [ChannelRow] {
        let kept = Set(rows.map(\.id))
        return original.filter { !kept.contains($0.id) }
    }
    func originalPosition(_ id: String) -> Int? { original.firstIndex { $0.id == id }.map { $0 + 1 } }

    mutating func shift(_ id: String, by step: Int) {
        guard step == 1 || step == -1, let i = rows.firstIndex(where: { $0.id == id }),
              rows.indices.contains(i + step) else { return }
        record()
        rows.swapAt(i, i + step)
    }

    mutating func move(_ id: String, to edge: VerticalEdge) {
        guard let index = rows.firstIndex(where: { $0.id == id }) else { return }
        move(IndexSet(integer: index), to: edge == .top ? 0 : rows.count)
    }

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
    @State private var discarding = false

    // Coming back to the foreground can refresh the board under this sheet.
    // Never attach an old order to the newly received revision.
    @State private var originalMode: ChannelModeView?
    @State private var originalCard: ChannelCard
    @State private var session: FeatureSession

    init(features: LiveFeatureData, directory: ChannelDirectory, selection: ChannelSelection, refresh: @escaping () -> Void) {
        self.features = features
        self.directory = directory
        self.selection = selection
        self.refresh = refresh
        _order = State(initialValue: UpcomingOrder(selection.editable))
        _originalMode = State(initialValue: directory.mode)
        _originalCard = State(initialValue: selection.detail.card)
        _session = State(initialValue: directory.session)
    }

    private var current: Bool {
        session == features.session && session == directory.session && originalMode == directory.mode &&
            originalCard == selection.detail.card && order.original == selection.editable
    }
    private var fresh: Bool { selection.programme?.canMoveFirst == true }

    var body: some View {
        NavigationStack {
            Group {
                if failed || !current {
                    ContentUnavailableView {
                        Label(failed ? "Check your lineup" : "The lineup changed", systemImage: "arrow.clockwise")
                    } description: {
                        Text(failed ? "This change couldn’t be confirmed. Refresh to see the current order." :
                             "Refresh the programme and check the latest order before editing again.")
                    } actions: {
                        Button("Refresh channel") { dismiss(); refresh() }
                    }
                } else {
                    ChannelActionLayout(actions: primaryAction) { inline in
                        editor(inline: inline)
                    }
                }
            }
            .background(ShellPalette.canvas)
            .ferrexPageTitle(reviewing ? "Review lineup" : "Edit upcoming")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(reviewing && current && !failed ? "Edit" : "Cancel") {
                        if failed || !current { dismiss(); refresh() }
                        else if reviewing { reviewing = false }
                        else if order.changed { discarding = true }
                        else { dismiss() }
                    }
                    .confirmationDialog("Discard changes to this run?", isPresented: $discarding, titleVisibility: .visible) {
                        Button("Discard changes", role: .destructive) { dismiss() }
                        Button("Keep editing", role: .cancel) {}
                    }
                }
                ToolbarItem(placement: .primaryAction) {
                    if !reviewing && current && !failed {
                        Button("Undo", systemImage: "arrow.uturn.backward") { order.undo() }.disabled(!order.canUndo)
                    }
                }
            }
            .disabled(submitting)
            .interactiveDismissDisabled(submitting || failed || order.changed)
        }
        .tint(GuideInk.accent)
    }

    private func editor<Actions: View>(inline: Actions?) -> some View {
        FerrexList {
            VStack(alignment: .leading, spacing: 8) {
                Text(fresh ? "This order applies to this run. Your saved lineup stays the same." :
                     "Only upcoming titles change. Your current programme and saved lineup stay the same.")
                if reviewing {
                    let count = order.rows.count
                    Text("New order · \(count) \(count == 1 ? "title" : "titles") · \(order.removed.count) removed")
                        .font(.subheadline.bold()).foregroundStyle(GuideInk.accent)
                } else {
                    Text(order.rows.contains(where: \.locked)
                         ? "Drag the handles to change the order. Required titles can move but must stay in the lineup."
                         : "Drag the handles to change the order. Tap the minus sign to remove a title.")
                        .font(.callout).foregroundStyle(GuideInk.quiet)
                }
                if order.rows.isEmpty {
                    Text(fresh ? "Undo a removal to keep at least one title." : "Playback will stop after this programme.")
                        .font(.callout.weight(.semibold))
                }
            }
            let shown = order.rows
            ForEach(Array(shown.enumerated()), id: \.element.id) { index, row in
                entry(row, index: index).moveDisabled(reviewing)
            }
            .onMove { indices, destination in
                if !reviewing && order.rows == shown { order.move(indices, to: destination) }
            }
            if !order.removed.isEmpty {
                Section("Removed from this run") {
                    ForEach(order.removed) { row in
                        VStack(alignment: .leading, spacing: 5) {
                            if let position = order.originalPosition(row.id) {
                                Text("Previously \(position)").font(.caption).foregroundStyle(GuideInk.quiet)
                            }
                            Text(row.title ?? "Unavailable programme")
                        }.accessibilityElement(children: .combine)
                    }
                }
            }
            if let inline { inline.listRowInsets(EdgeInsets()) }
        }
        .listBackToTop()
        .environment(\.editMode, .constant(reviewing ? .inactive : .active))
        .id(reviewing)
    }

    private func entry(_ row: ChannelRow, index: Int) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            if reviewing, let position = order.originalPosition(row.id), position != index + 1 {
                Text("Previously \(position)").font(.caption).foregroundStyle(GuideInk.quiet)
            }
            HStack {
                ProgrammeLine(row: row, number: index + 1, compact: !reviewing)
                    .accessibilityElement(children: .combine)
                    .accessibilityActions {
                        if !reviewing {
                            if index > 0 { Button("Move up") { order.shift(row.id, by: -1) } }
                            if index + 1 < order.rows.count { Button("Move down") { order.shift(row.id, by: 1) } }
                            if order.rows.count >= 4 {
                                if index > 0 { Button("Move to start") { order.move(row.id, to: .top) } }
                                if index < order.rows.count - 1 { Button("Move to end") { order.move(row.id, to: .bottom) } }
                            }
                        }
                    }
                if !reviewing && !row.locked {
                    Button(role: .destructive) { order.remove(row.id) } label: {
                        Image(systemName: "minus.circle").font(.title3).frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.borderless)
                    .accessibilityLabel("Remove \(row.title ?? "title") from position \(index + 1)")
                }
            }
        }
    }

    private var primaryAction: some View {
        let reviewed = reviewing
        let shown = order.rows
        return Button {
            guard reviewed == reviewing && shown == order.rows else { return }
            if reviewed { apply() } else { reviewing = true }
        } label: {
            Text(submitting ? "Applying…" : reviewing ? "Apply changes" : "Review changes")
                .frame(maxWidth: .infinity)
        }
        .buttonStyle(BrowsePrimaryAction())
        .disabled(submitting || !order.changed || (fresh && order.rows.isEmpty))
        .id(reviewing)
        .padding().background(.bar)
    }

    private func apply() {
        guard !submitting, !failed, reviewing, current, let programme = selection.programme, order.changed,
              !fresh || !order.rows.isEmpty else { return }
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
