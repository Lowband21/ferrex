import SwiftUI

/// A silent, forward-only preview. The current image remains until its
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

    var body: some View {
        VStack(spacing: 8) {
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
                Button(finder.search.entries[finder.search.focus].number == nil ? "From the start" : "From episode start") {
                    finder.restart()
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
        .onChange(of: holding) { _, held in
            if held, !voiceOver, !finder.scanning {
                finder.startScanning()
                heldScan = finder.scanning
            } else if !held, heldScan {
                heldScan = false
                if finder.notice == nil, scene == .active, !finished { finder.unfamiliar() }
                else { finder.stopScanning() }
            }
        }
    }

    private var controls: some View {
        ScrollView {
            VStack(spacing: verticalSize == .compact ? 8 : 14) {
                if let frame = finder.frame { position(frame) }
                if let notice = finder.notice {
                    Text(notice)
                        .font(.callout.weight(.medium))
                        .foregroundStyle(DetailPalette.warning)
                        .fixedSize(horizontal: false, vertical: true)
                    if finder.needsRefresh {
                        Button("Reload title") { end(.reload) }
                            .buttonStyle(.bordered)
                            .controlSize(.large)
                    } else if finder.canRetry {
                        Button("Retry preview") { finder.tryAgain() }
                            .buttonStyle(.bordered)
                            .controlSize(.large)
                    }
                }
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
            ProgressView(value: Double(index + 1), total: Double(count))
                .accessibilityHidden(true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("detail-place-location")
    }

    @ViewBuilder
    private func inspect(_ frame: PlaceFinder.Frame) -> some View {
        let episodes = frame.cursor.pass == .episodes
        let blocked = finder.loading && !finder.scanning
        let nextTitle = episodes || finder.nextEpisode ? "Next episode" : "Next moment"
        HStack(spacing: 12) {
            earlier(frame)
            Button {
                if finder.scanning { finder.stopScanning() }
                else { finder.startScanning() }
            } label: {
                Label(finder.scanning ? "Stop" : "Scan", systemImage: finder.scanning ? "pause.fill" : "play.fill")
                    .frame(minHeight: 44)
            }
            .disabled(!finder.scanning && (blocked || finder.next == nil || finder.notice != nil))
            .accessibilityHint("Advance one picture at a time. Tap Stop to pause.")
            .keyboardShortcut(.space, modifiers: [])
            Spacer(minLength: 0)
            Button { finder.step() } label: {
                HStack(spacing: 4) {
                    Text(nextTitle)
                    Image(systemName: "chevron.right")
                }
                .frame(minHeight: 44)
            }
            .disabled(finder.loading || finder.scanning || (finder.next == nil && !finder.nextEpisode))
            .keyboardShortcut(.rightArrow, modifiers: [])
            .accessibilityIdentifier("detail-place-next")
        }
        .font(.subheadline.weight(.semibold))
        Button { finder.unfamiliar() } label: {
            Label("This is new", systemImage: "arrow.uturn.backward")
                .frame(maxWidth: .infinity, minHeight: 26)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .tint(DetailPalette.play)
        .foregroundStyle(.black)
        .disabled(blocked || finder.canRetry)
        .accessibilityHint(episodes ? "Check the previous episode from the start." : "Review the previous moment before playing.")
        .accessibilityIdentifier("detail-place-unfamiliar")
        Button { finder.select() } label: {
            Text(episodes ? "Check this episode" : "Use this moment")
                .frame(minHeight: 44).contentShape(Rectangle())
        }
        .disabled(finder.loading || finder.scanning || finder.canRetry)
        .accessibilityIdentifier("detail-place-review")
        Text(guide(frame))
            .font(.callout).fixedSize(horizontal: false, vertical: true)
    }

    private func guide(_ frame: PlaceFinder.Frame) -> String {
        if finder.scanning {
            return heldScan ? "Release at the first picture you don’t remember." : "Choose This is new as soon as you’re unsure."
        }
        if frame.cursor.pass == .episodes {
            return "Look at the openings in order. At the first one you don’t remember, we’ll check the previous episode."
        }
        if finder.backedUp { return "Check the last familiar episode one moment at a time." }
        if finder.fromAnchor { return "Near the last time you used the controls. Move earlier if you need to." }
        if finder.nextEpisode { return "End of this episode’s previews. Continue to the next episode or start here." }
        if finder.next == nil { return "Last preview. Use this moment or move earlier." }
        if voiceOver { return "Move through the pictures in order. Choose This is new to go back one moment." }
        return "Step through the pictures or hold the image to scan. Release to go back one moment."
    }

    @ViewBuilder
    private func confirm(_ frame: PlaceFinder.Frame) -> some View {
        Text(finder.backedUp ? "One moment back, so you can see the lead-in." : "Start at the beginning of this moment?")
            .font(.callout).fixedSize(horizontal: false, vertical: true)
        Button { finder.select() } label: {
            HStack(spacing: 8) {
                if finder.committing { ProgressView().tint(.black); Text("Checking start…") }
                else { Label("Play from here", systemImage: "play.fill") }
            }
            .frame(maxWidth: .infinity, minHeight: 26)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .tint(DetailPalette.play)
        .foregroundStyle(.black)
        .disabled(finder.loading || finder.committing || finder.canRetry)
        .accessibilityIdentifier("detail-place-play")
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
