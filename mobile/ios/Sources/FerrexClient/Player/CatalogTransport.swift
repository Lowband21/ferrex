import AVFoundation
import SwiftUI
import FerrexDesign
import FerrexFoundation
import FerrexConnectFfi

final class CatalogVideoView: UIView {
    override class var layerClass: AnyClass { AVPlayerLayer.self }
    var video: AVPlayerLayer { layer as! AVPlayerLayer }
}

struct CatalogVideoLayer: UIViewRepresentable {
    let engine: AVPlayer
    func makeUIView(context: Context) -> CatalogVideoView {
        let view = CatalogVideoView()
        view.video.videoGravity = .resizeAspect
        return view
    }
    func updateUIView(_ view: CatalogVideoView, context: Context) { view.video.player = engine }
    static func dismantleUIView(_ view: CatalogVideoView, coordinator: ()) { view.video.player = nil }
}

private struct CatalogDecodedLayer: UIViewRepresentable {
    let video: UIView
    func makeUIView(context: Context) -> UIView { video }
    func updateUIView(_ view: UIView, context: Context) {}
}

struct CatalogPlayerScreen: View {
    let player: CatalogPlayer
    let title: String
    let phase: ScenePhase
    var notes: CatalogNotes?
    var privateFolder = true
    var order: CatalogWindow?
    var send: @MainActor (CatalogBrowser.Command) -> Void = { _ in }
    @State private var showQueue = false
    var minimize: (@MainActor () -> Void)? = nil
    let back: @MainActor () -> Void
    let revoke: @MainActor () -> Void
    @State private var scrubbing: Double?
    @State private var cues: CatalogCues?
    @State private var adjustment: Int32 = 0
    @State private var showSpectrum = false
    @State private var showLyrics = true
    @State private var follows = true

    private var cue: CatalogCue? {
        let position = player.seconds
        guard position.isFinite, position >= 0, position < Double(Int64.max) / 1000 else { return nil }
        return cues?.current(sourceMs: UInt64(position * 1000), adjustmentMs: adjustment)
    }

    var body: some View {
        VStack(spacing: 12) {
            if let minimize, player.listening {
                Button("Keep listening", systemImage: "chevron.down") { minimize() }
            }
            Text(title).font(.headline).lineLimit(2)
            if let artist = player.listeningArtist, !artist.isEmpty {
                Text(artist).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            }
            if let rate = player.playback.audioKbps {
                Text("AAC · stereo · \(rate) kbps").font(.caption).foregroundStyle(.secondary)
            } else if let notes, !notes.quality.isEmpty { Text(notes.quality).font(.caption).foregroundStyle(.secondary) }
            if let party = player.watchParty, party.state.available {
                Button(party.controlling ? "Party controls" : "Watch party", systemImage: "person.2") { party.open() }
                if party.controlling { WatchPartyStatus(party: party) }
            }
            if let order, player.watchParty?.controlling != true { queueBar(order) }
            if let tracks = notes?.cueTracks, !tracks.isEmpty {
                Menu {
                    ForEach(tracks, id: \.number) { track in
                        Button("\(track.number) · \(track.title)") { player.seek(Double(track.startMs) / 1000) }
                    }
                } label: {
                    if let index = cue?.track, tracks.indices.contains(Int(index)) {
                        Text(tracks[Int(index)].title).lineLimit(1)
                    } else { Text("Disc tracks") }
                }.disabled(!player.ready || player.leaving || player.uncertain)
            }
            if let link = notes?.related.first {
                let label = notes?.episode != nil
                    ? (link.sameTimeline ? "Switch to " : "Start ") + link.title
                    : (link.sameTimeline
                       ? (link.video ? "Watch here" : "Listen here")
                       : (link.video ? "Start video cut" : "Start recording"))
                Button(label) { transition(.switchCut(link.item, UInt64(max(0, player.seconds) * 1000))) }
                    .disabled(player.leaving || !player.ready)
            }
            HStack {
                if notes?.lyrics != nil {
                    Button(showLyrics && !showSpectrum ? "Hide lyrics" : "Lyrics") {
                        showLyrics = showSpectrum || !showLyrics
                        showSpectrum = false
                    }
                }
                if player.listening && !player.playback.video {
                    Button(showSpectrum ? "Hide spectrum" : "Spectrum") { showSpectrum.toggle() }
                }
            }
            Group {
                if showSpectrum && player.listening && !player.playback.video {
                    PlayingSpectrum(player: player, active: phase == .active)
                } else if showLyrics, let lyrics = notes?.lyrics {
                    sheet(lyrics)
                } else if player.playback.video {
                    if let decoder = player.videoDecoder {
                        CatalogDecodedLayer(video: decoder.view)
                    } else {
                        CatalogVideoLayer(engine: player.engine)
                    }
                } else if let cover = player.cover {
                    Image(uiImage: cover)
                        .resizable().scaledToFit()
                        .clipShape(RoundedRectangle(cornerRadius: 12))
                        .accessibilityHidden(true)
                } else {
                    Image(systemName: "waveform").font(.system(size: 56))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay {
                if !player.ready && player.errorMessage == nil { ProgressView() }
            }
            if let notice = player.languageNotice {
                Text(notice).font(.caption).foregroundStyle(.secondary)
            }
            if !player.audioTracks.isEmpty || !player.subtitles.isEmpty {
                HStack {
                    if !player.audioTracks.isEmpty { trackMenu(player.audioTracks, audio: true) }
                    if !player.subtitles.isEmpty { trackMenu(player.subtitles, audio: false) }
                }.disabled(player.leaving || !player.ready || player.uncertain)
            }
            if let skip = cue?.skip {
                let label = skip.kind == .opening ? "Skip opening" : skip.kind == .ending ? "Skip ending" : "Skip recap"
                Button(label) { player.seekHere(Double(skip.endMs) / 1000) }
                    .buttonStyle(.bordered).disabled(!player.ready || player.leaving || player.uncertain)
            }
            HStack {
                Text(clock(scrubbing ?? player.seconds))
                if player.duration > 0 {
                    Slider(value: Binding(get: { min(player.duration, scrubbing ?? player.seconds) },
                                          set: { scrubbing = $0 }),
                           in: 0...player.duration) { moving in
                        if !moving, let value = scrubbing { player.seekHere(value); scrubbing = nil }
                    }
                    .tint(.ferrex(.progress))
                    .accessibilityLabel("Position")
                    Text(clock(player.duration))
                }
            }
            .monospacedDigit()
            .disabled(!player.ready || player.leaving || player.uncertain)
            HStack(spacing: 32) {
                Button { player.skipHere(-10) } label: {
                    Label("Back ten seconds", systemImage: "gobackward.10")
                }
                Button { player.toggleHere() } label: {
                    Label(player.playing ? "Pause" : "Play", systemImage: player.playing ? "pause.fill" : "play.fill")
                }
                Button { player.skipHere(10) } label: {
                    Label("Forward ten seconds", systemImage: "goforward.10")
                }
            }
            .labelStyle(.iconOnly).font(.title).buttonStyle(.bordered)
            .disabled(!player.ready || player.leaving || player.uncertain)
            HStack {
                Button(player.leaving ? "Saving…" : player.uncertain ? "Retry save" : "Save and back") {
                    Task { if await player.finish() { back() } }
                }.buttonStyle(.ferrexFilled)
                if player.uncertain { Button("Leave without saving", action: back) }
            }
            .disabled(player.leaving)
        }
        .padding()
        .preferredColorScheme(.dark)
        .background(Color.black.ignoresSafeArea())
        .onChange(of: phase, initial: true) { _, new in player.sceneActive(new == .active) }
        .ferrexFeedback(feedback, toastEdge: .top)
        .task(id: player.playback.part) {
            cues = nil
            adjustment = 0
            scrubbing = nil
            if let notes { cues = CatalogCues(notes: notes); adjustment = notes.viewer?.lyricOffsetMs ?? 0 }
            showLyrics = !player.playback.video
            if !player.listening { await player.run(revoke) }
        }
        .onChange(of: player.ended) { _, ended in
            if ended, let party = player.watchParty, party.controlling {
                party.browse(finished: true)
                Task { if await player.finish() { back() } }
            } else if ended && !player.listening && order != nil { transition(.ended) }
        }
        .onDisappear { if !player.listening { player.stop() } }
        .watchPartySheet(player.watchParty, player: true)
        .privacySensitive(privateFolder)
    }

    private func trackMenu(_ options: [NativePlaybackTrack], audio: Bool) -> some View {
        Menu {
            if !audio && player.permitsOff {
                Button("Off") { player.selectTrack(audio: false, id: nil) }
            }
            ForEach(options, id: \.id) { track in
                Button {
                    player.selectTrack(audio: audio, id: track.id)
                } label: {
                    if track.selected { Label(track.name, systemImage: "checkmark") }
                    else { Text(track.name) }
                }
            }
        } label: {
            Label(audio ? "Audio" : "Subtitles", systemImage: audio ? "speaker.wave.2" : "captions.bubble")
        }
    }

    private func transition(_ step: CatalogBrowser.Step) {
        showQueue = false
        Task { if await player.finish() { send(.step(step)) } }
    }

    private func queueBar(_ order: CatalogWindow) -> some View {
        HStack(spacing: 24) {
            Button("Previous", systemImage: "backward.end.fill") { transition(.previous) }
                .disabled(order.index == 0 && order.repeat != .all)
            Button("Queue \(order.index + 1) / \(order.total)") { showQueue = true }
            Button("Next", systemImage: "forward.end.fill") { transition(.next) }
                .disabled(order.index + 1 >= order.total && order.repeat != .all)
        }
        .disabled(!player.ready || player.leaving)
        .sheet(isPresented: $showQueue) {
            NavigationStack {
                FerrexList {
                    Button(order.shuffled ? "Restore order" : "Shuffle") { send(.shuffle) }
                    Button(order.repeat == .off ? "Repeat off" : order.repeat == .all ? "Repeat all" : "Repeat one") {
                        send(.repeatMode)
                    }
                    ForEach(order.rows.indices, id: \.self) { index in
                        let row = order.rows[index]
                        if row.number == order.current {
                            Label(row.title.title, systemImage: "speaker.wave.2.fill").bold()
                        } else {
                            Button(row.title.title) { transition(.choose(row.number)) }
                                .disabled(!row.title.available)
                                .swipeActions {
                                    Button("Remove", role: .destructive) { send(.remove(row.number)) }
                                    if index > 0 {
                                        Button("Up") { send(.earlier(row.number, order.rows[index-1].number)) }
                                    }
                                }
                        }
                    }
                }.navigationTitle("Queue")
                    .toolbar { Button("Done") { showQueue = false } }
            }
        }
    }

    private func lineText(_ line: LyricLine, active: CatalogCue?) -> Text {
        guard let active, !active.word.isEmpty else { return Text(line.text) }
        var content = AttributedString(active.prior)
        var word = AttributedString(active.word)
        word.foregroundColor = Color.ferrex(.accent)
        content.append(word)
        content.append(AttributedString(active.rest))
        return Text(content)
    }

    private func sheet(_ lyrics: Lyrics) -> some View {
        let now = cue
        let active = now?.line.map { Int($0) }
        let timed = lyrics.lines.first?.atMs != nil
        return VStack(spacing: 8) {
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(lyrics.lines.indices, id: \.self) { index in
                            let line = lyrics.lines[index]
                            if timed {
                                Button {
                                    if let ms = cues?.seekTo(line: UInt32(index), adjustmentMs: adjustment) {
                                        player.seek(Double(ms) / 1000)
                                    }
                                } label: {
                                    lineText(line, active: index == active ? now : nil)
                                        .font(index == active ? .title3.bold() : .title3)
                                        .foregroundStyle(index == active ? Color.primary : Color.secondary)
                                        .multilineTextAlignment(.leading).frame(maxWidth: .infinity, alignment: .leading)
                                }.buttonStyle(.plain).id(index)
                                  .disabled(!player.ready || player.leaving || player.uncertain)
                            } else { Text(line.text).font(.title3) }
                        }
                    }.padding(.vertical, 30)
                }
                .onChange(of: active, initial: true) { _, current in
                    if follows, let current { proxy.scrollTo(current, anchor: .center) }
                }
                .onChange(of: follows) { _, follow in
                    if follow, let active { proxy.scrollTo(active, anchor: .center) }
                }
            }
            if timed {
                HStack {
                    Button("−") { adjustment = max(-30_000, adjustment - 100) }
                        .accessibilityLabel("Show lyrics 100 milliseconds later")
                    Button("\(adjustment) ms") { adjustment = 0 }.monospacedDigit()
                        .accessibilityLabel("Reset lyric timing")
                    Button("+") { adjustment = min(30_000, adjustment + 100) }
                        .accessibilityLabel("Show lyrics 100 milliseconds earlier")
                    Spacer()
                    Toggle("Follow", isOn: $follows).fixedSize()
                }.buttonStyle(.bordered)
            }
        }
    }

    private var feedback: [FerrexFeedback] {
        var reports: [FerrexFeedback] = []
        if let error = player.errorMessage {
            reports.append(FerrexFeedback("Playback", error, kind: player.playing ? .warningToast : .alert))
        }
        if player.uncertain {
            reports.append(FerrexFeedback("Save not confirmed", "Retry sends the same position before saving newer progress.",
                                          kind: .warningToast))
        }
        return reports
    }

    private func clock(_ time: Double) -> String {
        let seconds = Int(min(max(time, 0), Double(Int.max / 2)))
        return String(format: "%d:%02d", seconds / 60, seconds % 60)
    }
}
