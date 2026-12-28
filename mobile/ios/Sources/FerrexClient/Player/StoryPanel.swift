import SwiftUI
import UniformTypeIdentifiers

struct StoryPanel: View {
    @Bindable var story: StoryController
    @Environment(\.accessibilityEnabled) private var assisted
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilitySwitchControlEnabled) private var switchControl
    @Environment(\.scenePhase) private var scenePhase
    @State private var confirmErase = false
    @State private var playEdit: StorySavedEdit?
    @State private var deleteEdit: StorySavedEdit?
    @State private var importing = false

    var body: some View {
        ZStack {
            if let overlay = story.replayOverlay {
                replay(overlay)
            } else {
                Color.black.opacity(0.8).ignoresSafeArea()
                VStack {
                    HStack {
                        Text("Story").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                        Spacer()
                        back
                    }
                    if let status {
                        StoryStatus(message: status, waiting: story.busy || story.loadingContext)
                    }
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            if story.busy && !keepControls {
                                if story.participating {
                                    ProgressView().tint(.white)
                                    Text("Leaving now ends the replay for everyone.").font(.callout)
                                } else {
                                    ProgressView(story.editTitle == nil ? "Checking Story…" : "Preparing edit…").tint(.white)
                                }
                            } else if story.unverified {
                                Button("Check Story status") { story.refresh() }
                            } else if let prompt = story.confirmation {
                                Text(prompt.title).font(.headline)
                                Text(prompt.explanation)
                                Button(prompt.action) { story.confirm(prompt) }
                                    .buttonStyle(.borderedProminent)
                                    .accessibilityIdentifier("story-confirm-scope")
                                Button(prompt.recap ? "Back to video" : "Cancel", role: .cancel) { story.cancelConfirmation() }
                            } else if story.room != nil {
                                Text("Choose the same replay on every screen within 45 seconds. You’ll see only scenes everyone has played. The party stays paused.")
                                    .font(.callout)
                                Button("Show us why") { story.join(.callback) }
                                Button("Catch us up") { story.join(.recap) }
                            } else if !story.threads.isEmpty {
                                Button("Back to Story") { story.closeThreads() }
                                    .keyboardShortcut(.cancelAction)
                                if story.notice == nil {
                                    Text("Choose a name or phrase to revisit earlier mentions in order.")
                                        .font(.callout)
                                }
                                ForEach(Array(story.threads.enumerated()), id: \.offset) { index, phrase in
                                    Button { story.chooseThread(index) } label: {
                                        Text(verbatim: phrase).multilineTextAlignment(.leading)
                                    }
                                }
                            } else if story.composing || story.review != nil || story.otherCut != nil {
                                StoryEditorPanel(story: story)
                            } else if let picker = story.scenePicker {
                                StoryScenePanel(story: story, picker: picker).id(picker.id)
                            } else if let edits = story.edits {
                                editList(edits)
                            } else if story.source?.enabled == true {
                                StoryOptions(story: story, confirmErase: $confirmErase)
                            } else {
                                Text("Story brings you back to this spot after a replay. Turning it on stores the time ranges you play on your server for this account.")
                                Text(verbatim: StoryPreference.subtitleNote)
                                    .font(.callout)
                                if story.canManage {
                                    Button("Turn on Story") { story.setEnabled(true) }
                                        .buttonStyle(.borderedProminent)
                                } else {
                                    Text("Sign in with full access to turn on Story.")
                                }
                                StoryPauseToggle(story: story)
                            }
                        }
                        .buttonStyle(.bordered)
                        .disabled(story.busy)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical)
                    }
                    .scrollDismissesKeyboard(.interactively)
                }
                .padding(20)
                .frame(maxWidth: 500)
            }
        }
        .foregroundStyle(.white)
        .privacySensitive()
        .accessibilityAction(.escape) {
            if story.confirmation != nil { story.cancelConfirmation() }
            else if !story.busy, !story.threads.isEmpty { story.closeThreads() }
            else { story.leave() }
        }
        .fileImporter(isPresented: $importing, allowedContentTypes: [.json]) { [story, id = story.panelID] result in
            if case .success(let url) = result {
                Task { @MainActor in
                    guard let id, story.panelID == id else { return }
                    story.inspect(url)
                }
            }
        }
        .fileExporter(isPresented: Binding(get: { story.exportBytes != nil },
                                           set: { [id = story.panelID] showing in
                                               if !showing, story.panelID == id { story.dismissExport() }
                                           }),
                      document: story.exportBytes.map { StoryDocument(bytes: $0) }, contentType: .json,
                      defaultFilename: "story.ferrex.json") { [story, id = story.panelID] _ in
            Task { @MainActor in
                guard let id, story.panelID == id else { return }
                story.dismissExport()
            }
        }
        .storyEraseConfirmation($confirmErase) { [id = story.panelID] in
            guard let id, story.panelID == id else { return }
            story.setEnabled(false)
        }
        .confirmationDialog("Play full edit?", isPresented: selection($playEdit), titleVisibility: .visible,
                            presenting: playEdit) { edit in
            if edit.resumable {
                Button("Resume at \(time(Int(edit.position_ms / 1000)))") { story.playConfirmed(edit, restart: false) }
            }
            Button("Play from beginning") { story.playConfirmed(edit, restart: true) }
            Button("Cancel", role: .cancel) {}
        } message: { edit in
            Text("“\(edit.name)” may include scenes you haven't seen. Progress in this edit is saved separately from ordinary watch history.")
        }
        .confirmationDialog("Delete saved edit?", isPresented: selection($deleteEdit), titleVisibility: .visible,
                            presenting: deleteEdit) { edit in
            Button("Delete edit and progress", role: .destructive) { story.remove(edit) }
            Button("Cancel", role: .cancel) {}
        } message: { edit in
            Text("Remove “\(edit.name)” and its edit progress from this account on all devices?")
        }
    }

    private func replay(_ overlay: StoryReplayOverlay) -> some View {
        let pinned = assisted || voiceOver || switchControl
        let visible = overlay.shown(paused: story.paused, assisted: pinned)
        return ZStack {
            Color.black.ignoresSafeArea()
            if let engine = story.engine {
                CatalogVideoLayer(engine: engine)
                    .ignoresSafeArea()
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            } else if visible {
                ProgressView("Preparing edit…").tint(.white)
            }
            Color.clear
                .contentShape(Rectangle())
                .ignoresSafeArea()
                .onTapGesture { overlay.show() }
                .accessibilityHidden(true)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    replayStatus
                    Spacer(minLength: 0)
                    replayControls
                }
                VStack(spacing: 4) {
                    replayStatus
                    replayControls
                }
            }
            .padding(12)
            .background(.black.opacity(0.8))
            .frame(maxHeight: .infinity, alignment: .top)
            .opacity(visible ? 1 : 0)
            .allowsHitTesting(visible)
            .accessibilityHidden(!visible)
        }
        .statusBarHidden(!visible)
        .persistentSystemOverlays(visible ? .automatic : .hidden)
        .onChange(of: pinned) { _, _ in overlay.show() }
        .onChange(of: scenePhase) { _, phase in
            // PlayerScreen handles an installed decoder. Protect the gap too.
            if phase == .inactive, story.engine == nil { story.leave(resume: false) }
        }
    }

    private var replayStatus: some View {
        VStack(alignment: .leading, spacing: 4) {
            if story.participating {
                Text(story.paused ? "Waiting for everyone…" : "Party replay").font(.headline)
            } else if story.exchange != nil {
                Text("Replay exchange").font(.headline)
            } else if let origin = story.origin {
                Text(verbatim: origin.label).monospacedDigit().lineLimit(1).minimumScaleFactor(0.75)
            } else {
                Text(story.editTitle ?? "Replay").lineLimit(1)
            }
            Text("\(time(story.remaining)) remaining").monospacedDigit().font(.caption)
        }
    }

    private var replayControls: some View {
        HStack(spacing: 8) {
            if story.origin != nil {
                Button { story.changeScene(forward: false) } label: {
                    let title = story.exchange == nil ? (story.firstScene ? "Replay scene" : "Previous scene") : "Replay exchange"
                    Label(title, systemImage: "backward.end.fill")
                        .frame(width: 44, height: 44)
                }
                .accessibilityIdentifier("story-previous-scene")
            }
            if story.room == nil {
                Button { story.toggle() } label: {
                    Label(story.paused ? "Play" : "Pause", systemImage: story.paused ? "play.fill" : "pause.fill")
                        .frame(width: 44, height: 44)
                }
                .disabled(story.engine == nil)
                .keyboardShortcut(.space, modifiers: [])
            }
            if story.origin != nil, story.exchange == nil {
                Button { story.changeScene(forward: true) } label: {
                    Label("Next scene", systemImage: "forward.end.fill").frame(width: 44, height: 44)
                }
                .disabled(!story.canGoForward)
                .accessibilityIdentifier("story-next-scene")
            }
            if let enabled = story.captionsEnabled {
                Button { story.toggleCaptions() } label: {
                    Label(enabled ? "Turn captions off" : "Turn captions on",
                          systemImage: enabled ? "captions.bubble.fill" : "captions.bubble")
                        .frame(width: 44, height: 44)
                }
                .accessibilityIdentifier("story-captions")
            }
            back.frame(minWidth: 44).keyboardShortcut(.cancelAction)
        }
        .labelStyle(.iconOnly)
    }

    private var back: some View {
        Button { story.leave() } label: {
            Label(story.participating ? "End replay for everyone" : "Return to video",
                  systemImage: "arrow.uturn.backward").frame(minHeight: 44)
        }
        .accessibilityIdentifier("story-return")
    }

    /// Keep actions in place through a short lookup, a replay miss, or a
    /// retry. The status lives outside the scroller, above those actions.
    private var keepControls: Bool {
        story.room == nil && !story.unverified && story.edits == nil && !story.composing
            && story.review == nil && story.scenePicker == nil && story.otherCut == nil
    }

    private var status: String? {
        if let notice = story.notice { return notice }
        guard keepControls, story.threads.isEmpty, story.confirmation == nil else { return nil }
        if story.busy { return "Checking Story…" }
        if story.loadingContext {
            return story.includeEarlier ? "Checking earlier episodes…" : "Checking what you can replay here…"
        }
        if story.reportFailed { return "Couldn’t save the last few seconds. Check your connection and play a little more." }
        if story.contextFailed { return StoryContext.retry }
        if let context = story.context { return context.guidance(includeEarlier: story.includeEarlier) }
        return story.source?.enabled == true ? "Revisit scenes you’ve played, then return to this spot." : nil
    }

    @ViewBuilder private func editList(_ edits: [StorySavedEdit]) -> some View {
        Button("Back to Story") { story.hideEdits() }
        Text("Saved edits").font(.headline)
        Button(story.draft.scenes.isEmpty ? "Create a cut or callback" : "Continue draft") { story.compose() }
        Button("Import instructions…") { importing = true }
        Divider()
        if edits.isEmpty { Text("No edits saved for this video.") }
        ForEach(edits) { edit in
            HStack {
                VStack(alignment: .leading, spacing: 4) {
                    Text(edit.name).font(.headline)
                    if edit.duration_ms > 0 {
                        Text("\(time(Int(edit.position_ms / 1000))) of \(time(Int(edit.duration_ms / 1000)))")
                            .font(.caption).monospacedDigit()
                        Button("Play full edit…") { playEdit = edit }
                        Button("Play from a scene…") { story.browseScenes(edit) }
                    } else {
                        Text("Links for Show me why").font(.caption)
                    }
                    Button("Export instructions…") { story.export(edit) }
                }
                Spacer()
                Button(role: .destructive) { deleteEdit = edit } label: {
                    Label("Delete \(edit.name)", systemImage: "trash").labelStyle(.iconOnly)
                }
            }
            Divider()
        }
    }

    private func selection(_ edit: Binding<StorySavedEdit?>) -> Binding<Bool> {
        Binding(get: { edit.wrappedValue != nil }, set: { if !$0 { edit.wrappedValue = nil } })
    }

    private func time(_ seconds: Int) -> String {
        let tail = seconds % 60
        return "\(seconds / 60):\(tail < 10 ? "0" : "")\(tail)"
    }
}
