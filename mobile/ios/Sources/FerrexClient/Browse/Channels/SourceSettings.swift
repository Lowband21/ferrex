import SwiftUI
import FerrexConnectFfi

extension ScheduleProgress {
    var channelLabel: String {
        switch self {
        case .ordinary: "Normal viewing progress"
        case .retain: "Keep existing channel progress"
        case .beginning: "Separate · from the beginning"
        case .fromOrdinary: "Separate · from normal progress"
        }
    }
}

extension ScheduleRotation {
    var channelLabel: String {
        switch self {
        case .episode: "After each episode"
        case .turn: "After each turn"
        case .series: "After each series"
        }
    }
}

struct SourceSettings: View {
    let model: ChannelEditorModel
    let source: ScheduleSource
    @Environment(\.dismiss) private var dismiss
    @State private var progress: ScheduleProgress
    @State private var rotation: ScheduleRotation
    @State private var rerun: Bool
    @State private var removing = false

    init(model: ChannelEditorModel, source: ScheduleSource) {
        self.model = model
        self.source = source
        _progress = State(initialValue: source.progress)
        _rotation = State(initialValue: source.rotation)
        _rerun = State(initialValue: source.repeatWhenCaughtUp)
    }

    var body: some View {
        Form {
            Section {
                Text(model.names[source.sourceId] ?? (source.kind == .collection ? "Collection" : "Series"))
                    .font(.title2.bold())
            }
            Section {
                Picker("Progress", selection: $progress) {
                    Text("Normal viewing progress").tag(ScheduleProgress.ordinary)
                    if model.retained.contains(source.sourceId) {
                        Text("Keep channel progress").tag(ScheduleProgress.retain)
                    } else if progress == .retain {
                        Text("Choose a starting point").tag(ScheduleProgress.retain)
                    }
                    Text("Separate from the beginning").tag(ScheduleProgress.beginning)
                    Text("Separate from normal progress").tag(ScheduleProgress.fromOrdinary)
                }.pickerStyle(.inline)
            } footer: {
                Text(progress == .ordinary
                    ? "Use Continue Watching and update your usual viewing history."
                    : "Only this channel remembers where you stop. Existing channel progress stays in place.")
            }
            if source.kind == .collection {
                Section("Move to the next series") {
                    Picker("Move on", selection: $rotation) {
                        ForEach(model.options.rotations, id: \.self) { row in Text(row.channelLabel).tag(row) }
                    }.pickerStyle(.inline).labelsHidden()
                }
            }
            if model.options.repeat {
                Section {
                    Toggle("Repeat when caught up", isOn: $rerun)
                        .disabled(progress == .ordinary)
                } footer: {
                    Text(progress == .ordinary ? "Choose separate progress for reruns."
                        : "Turn this off to wait for new episodes after the last one plays.")
                }
            }
            Section {
                Button("Remove source", role: .destructive) { removing = true }
            }
        }
        .onChange(of: progress) { _, value in if value == .ordinary { rerun = false } }
        .confirmationDialog("Remove this source from the draft?", isPresented: $removing, titleVisibility: .visible) {
            Button("Remove source", role: .destructive) {
                model.sources.removeAll { $0.sourceId == source.sourceId }
                dismiss()
            }
        }
        .navigationTitle("Source settings")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button("Done") {
                    guard let index = model.sources.firstIndex(where: { $0.sourceId == source.sourceId }) else { return }
                    model.sources[index] = ScheduleSource(sourceId: source.sourceId, kind: source.kind,
                                                          target: source.target, rotation: rotation,
                                                          progress: progress, repeatWhenCaughtUp: progress != .ordinary && rerun)
                    dismiss()
                }.disabled(progress == .retain && !model.retained.contains(source.sourceId))
            }
        }
    }
}
