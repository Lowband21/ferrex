import SwiftUI
import UniformTypeIdentifiers

/// Only re-encoded instructions are offered to the document picker. The
/// exported file never contains the private name or a playable resource.
struct StoryDocument: FileDocument {
    static var readableContentTypes: [UTType] { [.json] }
    let bytes: Data

    init(bytes: Data) { self.bytes = bytes }

    init(configuration: ReadConfiguration) throws {
        guard let bytes = configuration.file.regularFileContents else { throw CocoaError(.fileReadCorruptFile) }
        self.bytes = try StoryManifest.decode(bytes).portableData()
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: bytes)
    }
}

struct StoryEditorPanel: View {
    @Bindable var story: StoryController

    var body: some View {
        Button(story.cuts == nil ? "Back" : "Back to draft") { story.closeEditor() }
        if let cuts = story.cuts {
            Text("Add scenes in their saved order. Each original cut, its links and its progress stay unchanged.")
                .font(.callout)
            ForEach(cuts) { edit in
                Button { story.addScenes(edit) } label: {
                    VStack(alignment: .leading) {
                        Text(verbatim: edit.name)
                        Text(time(edit.duration_ms)).font(.caption).monospacedDigit()
                    }
                }
            }
        } else if story.otherCut != nil {
            Text("Different cut").font(.headline)
            Text("If both versions are in your library, Ferrex can compare their picture and sound. This can take several minutes. You’ll review the results before importing.")
            Button("Compare local copies") { story.compare() }
        } else if let review = story.review {
            Text("Review import").font(.headline)
            if story.adjustments.indices.contains(story.reviewIndex) {
                comparison(story.adjustments[story.reviewIndex])
            } else {
                Text("All \(review.sources.count) files match your library. Import \(review.manifest.instructions.scenes.count) scenes as private instructions? No video is copied.")
            }
            name($story.importName)
            if story.reviewIndex + 1 < story.adjustments.count {
                Button("Next scene") { story.reviewStep(forward: true) }
            } else {
                Button("Import edit") { story.acceptImport() }
                    .disabled(StoryDraft(name: story.importName).title == nil)
            }
        } else {
            Text("Create a cut or callback").font(.headline)
            Text("Choose a start, then return to Story when the scene ends. The draft lasts until you close this video.")
                .font(.callout)
            name($story.draft.name)
            if let start = story.draft.marking {
                Text("Start at \(time(start))").monospacedDigit()
                Button("End scene here") { story.endScene() }
                Button("Discard start mark") { story.draft.marking = nil }
            } else if story.draft.scenes.count < 512 {
                Button("Start scene here") { story.startScene() }
                Button("Add last 12 seconds") { story.endScene() }
                if story.canAddLastReplay {
                    Button("Add last replay") { story.addLastReplay() }
                }
                Button("Add scenes from a saved cut…") { story.browseCuts() }
            }
            if let scene = story.draft.scenes.last {
                Divider()
                Text("Scene \(story.draft.scenes.count) · \(time(scene.start_ms))–\(time(scene.end_ms))")
                    .monospacedDigit()
                Button("Undo last scene") { story.draft.undo() }
                if !story.draft.includesCurrentFile {
                    Text("Include a scene from this video to save the new cut.").font(.callout)
                } else if story.draft.marking == nil {
                    Button("Save cut") { story.saveDraft(callback: false) }.disabled(story.draft.title == nil)
                    if story.draft.scenes.count >= 2 && scene.source == 0 {
                        Text("A callback replays earlier scenes when you reach the last scene and choose Show me why.")
                            .font(.callout)
                        Button("Save as callback") { story.saveDraft(callback: true) }
                            .disabled(story.draft.title == nil)
                    }
                }
            }
        }
    }

    @ViewBuilder private func comparison(_ change: StoryAdjustment) -> some View {
        Text("Scene \(story.reviewIndex + 1) of \(story.adjustments.count)").font(.headline)
        Text("Original   \(time(change.before.start_ms)) – \(time(change.before.end_ms))").monospacedDigit()
        Text("This cut   \(time(change.after.start_ms)) – \(time(change.after.end_ms))").monospacedDigit()
        Text("Picture and sound matched. Your played ranges stay with each version.").font(.callout)
        if story.reviewIndex > 0 {
            Button("Previous scene") { story.reviewStep(forward: false) }
        }
    }

    private func name(_ value: Binding<String>) -> some View {
        TextField("Private name", text: value)
            .autocorrectionDisabled()
            .padding(12)
            .background(.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
    }

    private func time(_ ms: UInt64) -> String {
        String(format: "%llu:%02llu.%03llu", ms / 60_000, ms / 1000 % 60, ms % 1000)
    }
}
