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
    var saveTiming: (@MainActor (Int32) async -> Bool)? = nil
    @State private var savingTiming = false
    @State private var timingFailed = false
    @State private var showQueue = false
    @State private var waitingForQueue = false
    var minimize: (@MainActor () -> Void)? = nil
    let back: @MainActor () -> Void
    let revoke: @MainActor () -> Void
    @State private var scrubbing: Double?
    @State private var cues: CatalogCues?
    @State private var adjustment: Int32 = 0
    @State private var showSpectrum = false
    @State private var showLyrics = true
    @State private var sheetIndex = 0

    private var selectedSheet: LyricTrack? {
        guard let notes, notes.lyricTracks.indices.contains(sheetIndex - 1) else { return nil }
        return notes.lyricTracks[sheetIndex - 1]
    }

    private func loadSheet(_ index: Int, in notes: CatalogNotes) {
        sheetIndex = index
        cues = CatalogCues(notes: notes, sheet: UInt32(index))
        follows = true
    }

    private func chooseSheet(_ index: Int, in notes: CatalogNotes) {
        loadSheet(index, in: notes)
        showSpectrum = false
        showLyrics = true
    }

    @ViewBuilder private var lyricMenu: some View {
        if let notes, !notes.lyricTracks.isEmpty {
            Menu {
                Button(notes.lyricLanguage ?? "Original") { chooseSheet(0, in: notes) }
                ForEach(notes.lyricTracks.indices, id: \.self) { i in
                    Button(notes.lyricTracks[i].language) { chooseSheet(i + 1, in: notes) }
                }
            } label: {
                Label(selectedSheet?.language ?? notes.lyricLanguage ?? "Original", systemImage: "globe")
            }.accessibilityLabel("Lyric language")
        }
    }
    @State private var follows = true

    private var cue: CatalogCue? { cue(at: player.seconds) }

    private func cue(at position: Double) -> CatalogCue? {
        guard position.isFinite, position >= 0, position < Double(Int64.max) / 1000 else { return nil }
        return cues?.current(sourceMs: UInt64(position * 1000), adjustmentMs: adjustment)
    }

    @ViewBuilder private var picture: some View {
        if let decoder = player.videoDecoder {
            CatalogDecodedLayer(video: decoder.view)
        } else {
            CatalogVideoLayer(engine: player.engine)
        }
    }

    private func videoLyrics(_ lyrics: Lyrics) -> some View {
        VStack(spacing: 6) {
            picture
            if lyrics.lines.first?.atMs != nil {
                TimelineView(.animation(minimumInterval: 0.05, paused: phase != .active || !player.playing)) { _ in
                    let current = cue(at: player.lyricSeconds)
                    if let line = current?.line, lyrics.lines.indices.contains(Int(line)) {
                        lineText(lyrics.lines[Int(line)], active: current)
                            .font(.headline).lineLimit(2).multilineTextAlignment(.center)
                    } else {
                        Color.clear
                    }
                }.frame(height: 52)
            } else {
                ScrollView {
                    Text(lyrics.lines.map(\.text).joined(separator: "\n")).frame(maxWidth: .infinity)
                }.frame(maxHeight: 108)
            }
        }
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
                Button(party.controlling ? (party.room?.programme?.live?.playlist != nil ? "Group controls" : "Party controls") : "Watch party", systemImage: "person.2") { party.open() }
                if party.controlling { WatchPartyStatus(party: party, plays: player.playing) }
                if party.controlling, let live = party.room?.programme?.live, live.playlist != nil {
                    HStack {
                        Button("Previous", systemImage: "backward.end.fill") { party.channelStep(previous: true) }
                            .disabled(!live.previous || !party.canControl)
                        Button("Next", systemImage: "forward.end.fill") { party.channelStep(previous: false) }
                            .disabled(!live.next || !party.canControl)
                    }
                }
            }
            if let order, player.watchParty?.controlling != true { queueBar(order) }
            if let tracks = notes?.cueTracks, !tracks.isEmpty {
                Menu {
                    ForEach(tracks, id: \.number) { track in
                        Button("\(track.number) · \(track.title)") { player.seekHere(Double(track.startMs) / 1000) }
                    }
                } label: {
                    if let index = cue?.track, tracks.indices.contains(Int(index)) {
                        Text(tracks[Int(index)].title).lineLimit(1)
                    } else { Text("Disc tracks") }
                }.disabled(!player.ready || player.leaving || player.uncertain)
            }
            if order != nil, player.watchParty?.controlling != true, let links = notes?.related,
               let first = links.first {
                Group {
                    if links.count == 1 {
                        Button(versionAction(first)) { selectVersion(first) }
                    } else {
                        Menu("Versions (\(links.count))") {
                            ForEach(links.indices, id: \.self) { index in
                                let link = links[index]
                                let label = notes?.episode != nil ? versionAction(link) : link.title + " · " + versionAction(link)
                                Button("\(index + 1). \(label)") { selectVersion(link) }
                            }
                        }
                    }
                }
                .disabled(player.leaving || !player.ready || player.uncertain)
            }
            HStack {
                if notes?.lyrics != nil {
                    Button(showLyrics && !showSpectrum ? "Hide lyrics" : "Lyrics") {
                        showLyrics = showSpectrum || !showLyrics
                        showSpectrum = false
                    }
                }
                lyricMenu
                if player.listening && !player.playback.video {
                    Button(showSpectrum ? "Hide spectrum" : "Spectrum") { showSpectrum.toggle() }
                }
            }
            Group {
                if showSpectrum && player.listening && !player.playback.video {
                    PlayingSpectrum(player: player, active: phase == .active)
                } else if player.playback.video {
                    if showLyrics, let lyrics = selectedSheet?.sheet ?? notes?.lyrics { videoLyrics(lyrics) }
                    else { picture }
                } else if showLyrics, let lyrics = selectedSheet?.sheet ?? notes?.lyrics {
                    // Redraw only the visible timed sheet at the faster
                    // rate. The clock is the player, including after a seek.
                    TimelineView(.animation(minimumInterval: 0.05,
                                            paused: phase != .active || !player.playing || lyrics.lines.first?.atMs == nil)) { _ in
                        sheet(lyrics, now: cue(at: player.lyricSeconds))
                    }.id(sheetIndex)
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
        .task(id: player.playbackInstance) {
            cues = nil
            adjustment = 0
            savingTiming = false
            timingFailed = false
            scrubbing = nil
            if let notes {
                let language = order?.reading?.language?.lowercased()
                let sheet = notes.lyricTracks.firstIndex { $0.language.lowercased() == language }
                loadSheet((sheet ?? -1) + 1, in: notes)
                adjustment = order?.reading?.adjustmentMs ?? notes.viewer?.lyricOffsetMs ?? 0
            }
            if player.playback.video || !player.listening { showSpectrum = false }
            showLyrics = order?.reading?.visible ?? !player.playback.video
            if !player.listening { await player.run(revoke) }
        }
        .onChange(of: player.seconds) { _, seconds in
            guard order?.skipThemes == true, notes?.episode != nil, phase == .active, scrubbing == nil,
                  player.watchParty?.controlling != true, player.ready, player.playing, !player.leaving, !player.uncertain,
                  seconds.isFinite, seconds >= 0, seconds < Double(Int64.max) / 1000,
                  let duration = player.playback.durationMs,
                  let end = cues?.automaticTheme(sourceMs: UInt64(seconds * 1000), durationMs: duration) else { return }
            player.seekHere(Double(end) / 1000)
        }
        .onChange(of: player.ended) { _, ended in
            if ended, !player.listening, let party = player.watchParty, party.controlling {
                party.browse(finished: true)
                Task { if await player.finish() { back() } }
            } else if ended && !player.listening && order != nil { transition(.ended) }
        }
        .onDisappear { if !player.listening { player.stop() } }
        .watchPartySheet(player.watchParty ?? player.queueParty, player: true)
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

    private func versionAction(_ link: CatalogRelated) -> String {
        if notes?.episode != nil { return (link.sameTimeline ? "Switch to " : "Start ") + link.title }
        return link.sameTimeline
            ? (link.video ? "Watch here" : "Listen here")
            : (link.video ? "Start video cut" : "Start recording")
    }

    private func selectVersion(_ link: CatalogRelated) {
        guard player.watchParty?.controlling != true, !player.leaving, player.ready, !player.uncertain else { return }
        let reading = notes?.lyrics.map { _ in
            CatalogLyricSelection(language: selectedSheet?.language ?? notes?.lyricLanguage,
                                  adjustmentMs: adjustment, visible: showLyrics && !showSpectrum)
        }
        transition(.switchCut(link.item, UInt64(max(0, player.lyricSeconds) * 1000), reading))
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
                    queueActions(order)
                    ForEach(order.rows.indices, id: \.self) { index in
                        let row = order.rows[index]
                        if row.number == order.current {
                            Label(row.title.title, systemImage: "speaker.wave.2.fill").bold()
                        } else {
                            Button(row.title.title) { transition(.choose(row.number)) }
                                .disabled(!row.title.available)
                                .swipeActions(edge: .leading, allowsFullSwipe: false) {
                                    if row.title.available {
                                        Button("Play next") { send(.playNext(row.number)) }.tint(.indigo)
                                    }
                                }
                                .swipeActions {
                                    Button("Remove", role: .destructive) { send(.remove(row.number)) }
                                    if index > 0 {
                                        Button("Up") { send(.earlier(row.number, order.rows[index-1].number)) }
                                    }
                                }
                        }
                    }
                }.id(order.start).navigationTitle("Queue")
                    .toolbar { Button("Done") { showQueue = false } }
            }
        }
    }

    @ViewBuilder
    private func queueActions(_ order: CatalogWindow) -> some View {
        if let play = player.playAcrossDevices {
            Button("Play on my devices", systemImage: "hifispeaker.2") {
                waitingForQueue = !play()
                if !waitingForQueue { showQueue = false }
            }
            if waitingForQueue {
                Text("The queue isn’t ready on the server. Check the connection and try again.").font(.caption)
            }
        }
        let after = order.start + UInt32(order.rows.count)
        if order.start > 0 || after < order.total {
            HStack {
                Button("Earlier") { if order.start > 0 { send(.queuePage(order.start - 1)) } }
                    .disabled(order.start == 0)
                Spacer()
                Text("\(order.start + 1)–\(after) of \(order.total)").font(.caption.monospacedDigit())
                Spacer()
                Button("Later") { send(.queuePage(after)) }.disabled(after == order.total)
            }.buttonStyle(.borderless)
            Button("Now playing") { send(.queuePage(nil)) }
        }
        if notes?.episode != nil {
            Toggle("Auto-skip themes", isOn: Binding(get: { order.skipThemes }, set: { send(.skipThemes($0)) }))
        }
        if let minutes = order.sleepMinutes {
            Button(minutes == 0 ? "Finish this item · Cancel" : "Cancel \(minutes) min sleep timer") {
                send(.sleep(nil))
            }
        } else if player.listening {
            Menu("Sleep timer", systemImage: "moon.zzz") {
                Button("Finish this item") { send(.sleep(0)) }
                Button("15 minutes") { send(.sleep(15)) }
                Button("30 minutes") { send(.sleep(30)) }
                Button("60 minutes") { send(.sleep(60)) }
            }
        }
        if order.canUndo { Button("Undo queue edit") { send(.undoQueue) } }
        Button(order.shuffled ? "Restore order" : "Shuffle") { send(.shuffle) }
        Button(order.repeat == .off ? "Repeat off" : order.repeat == .all ? "Repeat all" : "Repeat one") {
            send(.repeatMode)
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

    private func sheet(_ lyrics: Lyrics, now: CatalogCue?) -> some View {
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
                                        follows = true
                                        player.seekHere(Double(ms) / 1000)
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
                if let saveTiming, let saved = notes?.viewer?.lyricOffsetMs,
                   savingTiming || saved != adjustment {
                    Button(savingTiming ? "Saving…" : timingFailed ? "Couldn’t save timing · Retry" : "Save timing") {
                        let value = adjustment
                        let occurrence = player.playbackInstance
                        savingTiming = true
                        Task {
                            let success = await saveTiming(value)
                            guard player.playbackInstance == occurrence else { return }
                            timingFailed = !success
                            savingTiming = false
                        }
                    }.disabled(savingTiming)
                }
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
