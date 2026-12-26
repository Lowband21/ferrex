import Foundation
import SwiftUI
import FerrexFoundation

struct StoryScenePicker {
    struct Start: Identifiable, Equatable {
        let id: Int
        let positionMS: UInt64
        let episode: String?

        var time: String {
            let seconds = positionMS / 1_000
            let minutes = String(format: "%02llu:%02llu", seconds / 60 % 60, seconds % 60)
            let whole = seconds < 3_600 ? minutes : "\(seconds / 3_600):\(minutes)"
            let ms = positionMS % 1_000
            return ms == 0 ? whole : whole + String(format: ".%03llu", ms)
        }
    }

    let id = UUID()
    let edit: StorySavedEdit
    let scenes: [Start]

    init(edit: StorySavedEdit, manifest: StoryManifest) throws {
        // durationMS validates all scene and source references before indexing.
        guard edit.valid, edit.duration_ms > 0, manifest.durationMS == edit.duration_ms,
              let order = manifest.instructions.order, !order.isEmpty else { throw NativeRequestError.undecodable }
        var position: UInt64 = 0
        var starts = [Start]()
        for (index, reference) in order.enumerated() {
            // Each occurrence gets its own offset, including repeated scenes.
            let scene = manifest.instructions.scenes[Int(reference)]
            let work = manifest.editions[Int(scene.source)].work
            var label: String?
            if let season = work.season, let episode = work.episode {
                label = "S\(season) E\(episode)"
            }
            starts.append(Start(id: index, positionMS: position, episode: label))
            position += scene.end_ms - scene.start_ms
        }
        self.edit = edit
        self.scenes = starts
    }
}

struct StoryScenePanel: View {
    let story: StoryController
    let picker: StoryScenePicker
    @State private var selection: StoryScenePicker.Start?

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 12) {
            Button("Back to saved edits") { story.closeScenes() }
            Text("Play from a scene").font(.headline)
            Text(verbatim: picker.edit.name)
            Text("This edit may include scenes you haven’t seen. Times are measured from the start of the edit.")
                .font(.callout)
            ForEach(picker.scenes) { scene in
                Button { selection = scene } label: {
                    HStack {
                        Text("Scene \(scene.id + 1)")
                        if let episode = scene.episode { Text(verbatim: episode).font(.callout) }
                        Spacer(minLength: 4)
                        Text(verbatim: scene.time).monospacedDigit()
                    }
                    .frame(minHeight: 36)
                }
            }
        }
        .confirmationDialog("Play this edit?", isPresented: Binding(
            get: { selection != nil }, set: { if !$0 { selection = nil } }
        ), titleVisibility: .visible, presenting: selection) { scene in
            Button("Play from scene \(scene.id + 1)") { story.playScene(index: scene.id, in: picker.id) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("This edit may include scenes you haven’t seen. Its progress is saved separately from ordinary watch history.")
        }
    }
}
