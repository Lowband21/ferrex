import SwiftUI
import FerrexConnectFfi
import FerrexDesign

extension ScheduleProgress {
    var channelLabel: String {
        switch self {
        case .ordinary: "Library history"
        case .retain: "Independent · keep saved place"
        case .beginning: "Independent · from the beginning"
        case .fromOrdinary: "Independent · from the library"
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
        FerrexForm {
            Section {
                Text(model.names[source.sourceId] ?? (source.kind == .collection ? "Collection" : "Series"))
                    .font(.title2.bold())
            }
            Section {
                Picker("Watch history", selection: $progress) {
                    Text("Library history").tag(ScheduleProgress.ordinary)
                    if model.retained.contains(source.sourceId) {
                        Text("Independent · keep saved place").tag(ScheduleProgress.retain)
                    } else if progress == .retain {
                        Text("Choose a starting point").tag(ScheduleProgress.retain)
                    }
                    Text("Independent · from the beginning").tag(ScheduleProgress.beginning)
                    Text("Independent · from the library").tag(ScheduleProgress.fromOrdinary)
                }.pickerStyle(.inline)
            } footer: {
                Text(progress == .ordinary
                    ? "Library history updates for everyone who watches. With shared progress, the group keeps one saved place."
                    : "Only the channel remembers where you stop. Everyone’s library history stays unchanged. Starting points apply to individual playback.")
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
                        .toggleStyle(.ferrex)
                        .disabled(progress == .ordinary)
                } footer: {
                    Text(progress == .ordinary ? "Choose Independent for reruns."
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
        .ferrexPageTitle("Source settings")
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
