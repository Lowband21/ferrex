import SwiftUI
import FerrexDesign

/// A silent preview with a forward-only scan. The current image remains until its
/// successor arrives, so a release always acts on the picture on screen.
struct PlaceFinderView: View {
    enum Exit { case play, cancel, reload }
    let finder: PlaceFinder
    let finish: (Exit) -> Void

    @Environment(\.scenePhase) private var scene
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.verticalSizeClass) private var verticalSize
    @GestureState private var holding = false
    @State private var heldScan = false
    @State private var finished = false
    @State private var scrub: Double?

    var body: some View {
        VStack(spacing: 8) {
            if !finder.revealing {
                introduction
            } else {
                header
                GeometryReader { area in
                    if scene == .active, finder.current {
                        if area.size.width > area.size.height * 1.5 {
                            HStack(spacing: 16) {
                                preview
                                controls.frame(width: min(370, area.size.width * 0.46))
                            }
                        } else {
                            VStack(spacing: 14) {
                                preview.frame(height: min(area.size.height * 0.46, area.size.width * 0.65))
                                controls
                            }
                        }
                    }
                }
            }
        }
        .frame(maxWidth: 1_120)
        .padding(.horizontal, 16)
        .padding(.bottom, 8)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.black.ignoresSafeArea())
        .foregroundStyle(DetailPalette.text)
        .tint(DetailPalette.accent)
        .preferredColorScheme(.dark)
        .privacySensitive()
        .interactiveDismissDisabled()
        .accessibilityAction(.escape) { end(.cancel) }
        .onChange(of: scene) { _, phase in if phase != .active { end(.cancel) } }
        .onChange(of: finder.confirmed) { _, result in if result != nil { end(.play) } }
        .onDisappear { if !finished { finder.close() } }
        .ferrexFeedback(finder.revealing ? feedback : nil)
        .onChange(of: finder.frame?.cursor) { _, _ in scrub = nil }
        .task {
            finder.open()
            while !Task.isCancelled && !finished {
                guard finder.current else { end(.cancel); return }
                do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
            }
        }
    }

    private func end(_ exit: Exit) {
        guard !finished else { return }
        finished = true
        finish(scene == .active && finder.current ? exit : .cancel)
    }

    private var introduction: some View {
        let episodes = finder.search.initial.pass == .episodes
        let step = episodes ? "episode" : "moment"
        return GeometryReader { area in
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Label("Find my place", systemImage: "photo.on.rectangle.angled")
                        .font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    Text(episodes
                         ? "Browse one silent picture per episode. Look inside the last one you remember."
                         : "Use silent previews to find the last moment you remember.")
                    Group {
                        if voiceOver {
                            Text("Choose Next to advance or Earlier to go back one picture.")
                        } else {
                            Text("Hold the picture to scan. Let go at the first unfamiliar picture. We’ll go back one \(step).")
                        }
                        Text("You may see something new. Only “Play from here” changes your saved place.")
                    }
                    .font(.callout)
                    .foregroundStyle(DetailPalette.muted)
                    if let notice = finder.notice {
                        Text(notice).font(.callout).accessibilityIdentifier("detail-place-welcome-error")
                    }
                    Button {
                        if finder.needsRefresh { end(.reload) }
                        else if finder.canRetry { finder.tryAgain() }
                        else { finder.reveal() }
                    } label: {
                        Text(finder.needsRefresh ? "Reload title" : finder.canRetry ? "Try again" : "Show previews")
                            .frame(maxWidth: .infinity, minHeight: 26)
                    }
                    .controlSize(.large)
                    .buttonStyle(.ferrexFilled)
                    .accessibilityIdentifier("detail-place-show")
                    Button(role: .cancel) { end(.cancel) } label: {
                        Text("Cancel").frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
                    }
                    .keyboardShortcut(.cancelAction)
                }
                .frame(maxWidth: 480)
                .padding(.horizontal, 8)
                .frame(maxWidth: .infinity, minHeight: area.size.height)
            }
            .scrollBounceBehavior(.basedOnSize)
        }
    }

    private var header: some View {
        HStack(spacing: 14) {
            Button(role: .cancel) { end(.cancel) } label: {
                Text("Cancel").frame(minHeight: 44).contentShape(Rectangle())
            }
            .keyboardShortcut(.cancelAction)
            Spacer(minLength: 0)
            Text("Find my place").font(.headline).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            Menu {
                if let episode = finder.resumeEpisode {
                    Button("Start of \(episode) · Resume episode") { finder.browseResumeEpisode() }
                }
                Button(finder.search.entries[finder.search.focus].number == nil ? "From the start" : "From episode start") {
                    finder.restart()
                }
                if finder.search.entries.count > 1, finder.frame?.cursor.pass == .moments {
                    Button("Browse episodes") { finder.browseEpisodes() }
                }
                if finder.adjacentSeason(forward: true) != nil {
                    Button("Next season") { finder.jumpSeason(forward: true) }
                }
                let previous = finder.adjacentSeason(forward: false)
                if previous != nil {
                    Button("Previous season") { finder.jumpSeason(forward: false) }
                }
                if finder.search.entries.count > 1, previous?.entry != 0,
                   finder.frame?.cursor != PlaceSearch.Cursor(pass: .episodes, entry: 0) {
                    Button("From the first episode") { finder.restart(episodes: true) }
                }
            } label: {
                Image(systemName: "ellipsis.circle")
                    .font(.title3)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("Change starting point")
            .disabled(finder.committing || finder.scanning || finder.loading || finder.needsRefresh)
        }
    }

    private var preview: some View {
        ZStack {
            Color.black
            if let picture = finder.picture {
                Image(uiImage: picture)
                    .resizable()
                    .scaledToFit()
                    .accessibilityLabel("Silent preview")
            } else if finder.notice != nil {
                Image(systemName: "photo.badge.exclamationmark")
                    .font(.largeTitle).foregroundStyle(DetailPalette.muted).accessibilityHidden(true)
            }
            if finder.loading {
                ProgressView()
                    .tint(.white)
                    .padding(12)
                    .background(.black.opacity(0.72), in: Circle())
                    .accessibilityLabel("Loading preview")
            }
        }
        .contentShape(Rectangle())
        .gesture(LongPressGesture(minimumDuration: 0.35, maximumDistance: 80)
            .sequenced(before: DragGesture(minimumDistance: 0))
            .updating($holding) { value, held, _ in
                if case .second(true, _) = value { held = true }
            })
        .simultaneousGesture(TapGesture().onEnded {
            guard !voiceOver, !heldScan, finder.notice == nil else { return }
            if finder.scanning { finder.unfamiliar() }
            else if finder.next != nil { finder.step() }
        })
        .onChange(of: holding) { _, held in
            if held, !voiceOver, !finder.scanning, !finder.loading, finder.next != nil, finder.notice == nil {
                heldScan = true
                finder.startScanning(immediate: true)
            } else if !held, heldScan {
                heldScan = false
                if finder.notice == nil, scene == .active, !finished { finder.unfamiliar() }
                else { finder.stopScanning() }
            }
        }
    }

    private var feedback: FerrexFeedback? {
        guard let notice = finder.notice else { return nil }
        let action: FerrexStatusAction?
        if finder.needsRefresh { action = FerrexStatusAction("Reload title") { end(.reload) } }
        else if finder.canRetry { action = FerrexStatusAction("Retry preview") { finder.tryAgain() } }
        else { action = nil }
        return FerrexFeedback("Find my place", notice, action: action)
    }

    private var controls: some View {
        ScrollView {
            VStack(spacing: verticalSize == .compact ? 8 : 14) {
                if let frame = finder.frame { position(frame) }
                if let frame = finder.frame {
                    if frame.cursor.pass == .confirm { confirm(frame) }
                    else { inspect(frame) }
                } else if finder.notice == nil {
                    Text("Finding a starting point…").font(.callout).foregroundStyle(DetailPalette.muted)
                }
                if !finder.needsRefresh, let original = finder.originalPlace {
                    Text("Original resume · \(original.label)")
                        .monospacedDigit()
                        .font(.footnote)
                        .foregroundStyle(DetailPalette.muted)
                }
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: 500)
            .frame(maxWidth: .infinity)
            .padding(.bottom, 4)
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    private func position(_ frame: PlaceFinder.Frame) -> some View {
        let entry = finder.search.entries[frame.cursor.entry]
        let episodes = frame.cursor.pass == .episodes
        let index = episodes ? frame.cursor.entry : frame.cursor.mark
        let count = episodes ? finder.search.entries.count : frame.places.marks.count
        let time = StoryMoment.timestamp(frame.mark.start_ms)
        let location = entry.number.map { episodes ? $0 : "\($0) · \(time)" } ?? time
        let label = Text(location).font(.title2.weight(.semibold)).monospacedDigit()
        let counter = Text(episodes ? "Episode \(index + 1) of \(count)" : "Moment \(index + 1) of \(count)")
            .font(.subheadline).monospacedDigit()
            .foregroundStyle(DetailPalette.muted)
        return VStack(spacing: 6) {
            ViewThatFits(in: .horizontal) {
                HStack { label.fixedSize(); Spacer(minLength: 8); counter.fixedSize() }
                VStack(spacing: 4) { label; counter }
            }
            if finder.scanning || frame.cursor.pass == .confirm {
                ProgressView(value: Double(index + 1), total: Double(count))
                    .tint(DetailPalette.progress)
                    .accessibilityHidden(true)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("detail-place-location")
    }

    private func timeline(_ frame: PlaceFinder.Frame, count: Int) -> some View {
        let episodes = frame.cursor.pass == .episodes
        let selected = episodes ? frame.cursor.entry : frame.cursor.mark
        let index = min(count - 1, max(0, Int(scrub?.rounded() ?? Double(selected))))
        let label = episodes ? finder.search.entries[index].number ?? "Episode \(index + 1)"
            : StoryMoment.timestamp(frame.places.marks[index].start_ms)
        return VStack(spacing: 0) {
            HStack {
                Text(scrub == nil ? (finder.loading ? "Loading preview…" : "Slide to jump") : "Jump to \(label)")
                    .font(.footnote).monospacedDigit().foregroundStyle(DetailPalette.muted)
                Spacer(minLength: 8)
                Button { finder.startScanning() } label: {
                    Text("Scan ahead").frame(minHeight: 44).contentShape(Rectangle())
                }
                .disabled(finder.loading || finder.next == nil || finder.notice != nil || scrub != nil)
                .keyboardShortcut(.space, modifiers: [])
                .accessibilityIdentifier("detail-place-scan")
            }
            Slider(value: Binding(get: { scrub ?? Double(selected) }, set: { scrub = $0 }),
                   in: 0...Double(count - 1), step: 1) { editing in
                guard !editing, let pending = scrub else { return }
                scrub = nil
                finder.jump(to: Int(pending.rounded()))
            }
            .disabled(finder.loading || finder.notice != nil)
            .accessibilityLabel(episodes ? "Browse episodes" : "Browse moments")
            .accessibilityValue(label)
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: finder.jump(to: selected + 1)
                case .decrement: finder.jump(to: selected - 1)
                @unknown default: break
                }
            }
            .accessibilityIdentifier("detail-place-seek")
        }
    }

    @ViewBuilder
    private func inspect(_ frame: PlaceFinder.Frame) -> some View {
        let episodes = frame.cursor.pass == .episodes
        let count = episodes ? finder.search.entries.count : frame.places.marks.count
        let nextTitle = episodes || finder.nextEpisode ? "Next episode" : "Next moment"
        if finder.scanning {
            Button { finder.stopScanning() } label: {
                Text(finder.next == nil ? "Keep picture" : "Pause scan")
                    .frame(minHeight: 44).contentShape(Rectangle())
            }
            .keyboardShortcut(.space, modifiers: [])
            Button { finder.unfamiliar() } label: {
                Label("This is new", systemImage: "arrow.uturn.backward")
                    .frame(maxWidth: .infinity, minHeight: 26)
            }
            .buttonStyle(.ferrexFilled)
            .controlSize(.large)
            .accessibilityIdentifier("detail-place-unfamiliar")
        } else {
            if count > 1 { timeline(frame, count: count) }
            HStack(spacing: 12) {
                earlier(frame)
                Spacer(minLength: 0)
                Button { finder.step() } label: {
                    HStack(spacing: 4) {
                        Text(nextTitle)
                        Image(systemName: "chevron.right")
                    }
                    .frame(maxWidth: .infinity, minHeight: 26)
                }
                .buttonStyle(.ferrexFilled)
                .controlSize(.large)
                .disabled(finder.loading || (finder.next == nil && !finder.nextEpisode) || finder.canRetry)
                .keyboardShortcut(.rightArrow, modifiers: [])
                .accessibilityIdentifier("detail-place-next")
            }
            .font(.subheadline.weight(.semibold))
            Button {
                if frame.cursor == finder.frame?.cursor { finder.select() }
            } label: {
                let episode = finder.search.entries[frame.cursor.entry].number ?? "this episode"
                Text(episodes ? "Look inside \(episode)" : "Choose this moment")
                    .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.bordered)
            .disabled(finder.loading || finder.canRetry)
            .accessibilityIdentifier("detail-place-review")
        }
        Text(guide(frame))
            .font(.callout).foregroundStyle(DetailPalette.muted).fixedSize(horizontal: false, vertical: true)
    }

    private func guide(_ frame: PlaceFinder.Frame) -> String {
        if finder.scanning {
            if heldScan { return "Release at the first picture you don’t remember." }
            if finder.next == nil {
                return "Last picture. Keep it if it’s familiar, or choose “This is new” to go back."
            }
            return frame.cursor.pass == .episodes
                ? "Choose “This is new” to look inside the previous episode."
                : "Choose “This is new” to review the previous moment before playing."
        }
        if frame.cursor.pass == .episodes {
            return "Find the last episode you remember, then look inside it."
        }
        if finder.backedUp { return "Check the last familiar episode one moment at a time." }
        if finder.fromAnchor { return "Near the last time you used the controls. Move earlier if you need to." }
        if frame.cursor == finder.search.initial, let episode = finder.resumeEpisode {
            return "Resume is in \(episode). We started earlier in case autoplay kept going."
        }
        if finder.nextEpisode { return "End of this episode’s previews. Continue to the next episode or start here." }
        if finder.next == nil { return "Last preview. Use this moment or move earlier." }
        if voiceOver { return "Move through the pictures in order. Choose Earlier to go back one moment." }
        return "Tap the picture to advance. Hold to scan."
    }

    @ViewBuilder
    private func confirm(_ frame: PlaceFinder.Frame) -> some View {
        Button {
            if frame.cursor == finder.frame?.cursor { finder.play() }
        } label: {
            HStack(spacing: 8) {
                if finder.committing { ProgressView().tint(DetailPalette.text); Text("Checking start…") }
                else { Label("Play from here", systemImage: "play.fill") }
            }
            .frame(maxWidth: .infinity, minHeight: 26)
        }
        .buttonStyle(.ferrexFilled)
        .controlSize(.large)
        .tint(DetailPalette.play)
        .disabled(finder.loading || finder.committing || finder.canRetry)
        .accessibilityIdentifier("detail-place-play")
        Text(finder.backedUp ? "One moment earlier. Choose Earlier to go back again." : "Cancel to keep your saved place.")
            .font(.callout).fixedSize(horizontal: false, vertical: true)
        HStack(spacing: 20) {
            earlier(frame)
            Spacer(minLength: 0)
            Button { finder.explore() } label: {
                Text("Keep looking").frame(minHeight: 44).contentShape(Rectangle())
            }
        }
        .disabled(finder.committing || finder.loading)
    }

    private func earlier(_ frame: PlaceFinder.Frame) -> some View {
        Button { finder.earlier() } label: {
            Label("Earlier", systemImage: "chevron.left").frame(minHeight: 44)
        }
        .disabled(finder.search.earlier(frame.cursor) == nil || finder.scanning || finder.loading)
        .accessibilityHint(frame.cursor.mark == 0 ? "Check the previous episode from its start." : "Move back one moment.")
        .keyboardShortcut(.leftArrow, modifiers: [])
        .accessibilityIdentifier("detail-place-earlier")
    }
}
