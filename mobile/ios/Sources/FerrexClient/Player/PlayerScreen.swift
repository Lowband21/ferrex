import SwiftUI
import FerrexDesign
import FerrexConnectFfi
import FerrexFoundation

/// The picture recognizer is a sibling behind the controls. A button, a
/// sheet or a thumb drag never also toggles visibility.
struct PlayerScreen: View {
    let controller: PlayerController
    @State private var display = PlayerDisplay()
    @State private var feedback = FerrexToastCenter()
    @State private var visible = true
    @State private var scrubbing = false
    @State private var choosingRoute = false
    @State private var sheet: PlayerSheet?
    @State private var panel: FilmPanel?
    @State private var film: NativeFilmView?
    @State private var interaction = 0
    @State private var endingLineup: Int?
    @State private var unsettledExchange = false
    @State private var restoring: Int?
    @State private var hiddenPlace: Int?
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.verticalSizeClass) private var verticalSize

    var body: some View {
        if let session = controller.channel, let launch = session.launch,
           let browser = session.library, let video = browser.screen.playback {
            ChannelLibraryScreen(controller: controller, session: session, video: video,
                                 launch: launch, detail: browser.screen.detail, phase: scenePhase)
                // A title that is opened once more after an outage keeps its launch.
                .id(ObjectIdentifier(video))
        } else { ordinary }
    }

    /// The film and what lies over it.
    private var layers: some View {
        let cut = controller.cut
        return ZStack {
            Color.black.ignoresSafeArea()
            PlayerSurface(controller: controller, display: display)
                .animation(reduceMotion ? nil : .cut) {
                    $0.modifier(HeldPicture(slot: cut.showsBoth ? display.slot : nil, aspect: cut.onward?.aspect,
                                            sizing: display.sizing))
                }
                .opacity(cut.stage == nil || cut.showsHeld && !display.asleep ? 1 : 0)
                .ignoresSafeArea()
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            if let stage = cut.stage {
                CutView(cut: cut, stage: stage, display: display, done: controller.close)
                    .dynamicTypeSize(...DynamicTypeSize.accessibility2)
                    .transition(.opacity.animation(.easeOut(duration: 0.2)))
            } else if controller.story.showing {
                if controller.story.exchange != nil, controller.story.replayOverlay == nil {
                    StoryExchangePanel(story: controller.story) { controller.seek(to: $0) }
                } else {
                    StoryPanel(story: controller.story)
                }
            } else {
                content
                about
                if !scrubbing, panel == nil, sheet == nil, let marker = controller.currentMarker {
                    let generation = controller.playbackGeneration
                    let label = marker.kind == "opening" ? "Skip opening" : marker.kind == "ending" ? "Skip ending" : "Skip recap"
                    Button(label) { controller.skip(marker, generation: generation) }
                        .buttonStyle(.ferrexFilled)
                        .padding(.trailing, 20)
                        .padding(.bottom, visible ? 124 : 28)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                }
                if controller.channel == nil, let party = controller.party {
                    WatchPartyStatus(party: party, plays: controller.status == .playing)
                }
            }
        }
        .onChange(of: cut.stage == nil) { _, over in
            // What comes begins, or goes on, with nothing over it.
            if over, controller.holdsItem, !voiceOver { visible = false }
        }
        .onChange(of: cut.trouble) { _, message in
            guard let message else { return }
            guard let offer = controller.offer else { return display.message = message }
            feedback.show(message, action: FerrexStatusAction(offer.invitation, perform: controller.playOffer),
                          duration: .seconds(7))
        }
        .onChange(of: scenePhase == .background, initial: true) { _, hidden in cut.hidden = hidden }
    }

    private var ordinary: some View {
        layers
        .tint(.ferrex(.accent))
        .statusBarHidden(!visible || controller.cut.stage != nil)
        .persistentSystemOverlays(visible && controller.cut.stage == nil ? .automatic : .hidden)
        .watchPartySheet(controller.channel == nil ? controller.party : nil, player: true)
        .sheet(item: $sheet) { choice in
            PlayerOptions(choice: choice, controller: controller, display: display,
                          generation: controller.playbackGeneration)
        }
        .ferrexToastHost(sheet == nil && controller.party?.showing != true ? feedback : nil, at: .top)
        .onChange(of: display.message) { _, message in
            guard let message else { return }
            feedback.show(message, duration: .seconds(7))
            display.message = nil
        }
        .confirmLineupEnd($endingLineup, controller: controller)
        .onChange(of: controller.playbackGeneration) { _, _ in
            endingLineup = nil
            restoring = nil
            unsettledExchange = false
            sheet = nil
            panel = nil
            scrubbing = false
            choosingRoute = false
            show()
        }
        .onChange(of: controller.status) { _, status in
            if status != .playing && status != .buffering { show() }
            if case .failed = status { sheet = nil }
            if controller.engine == nil || status == .loading { panel = nil }
        }
        .onChange(of: controller.story.eraseReceipt) { _, receipt in
            if receipt != nil { display.message = "Story is off. Only your Story data was deleted." }
        }
        .onChange(of: controller.catchUpNotice, initial: true) { _, message in
            if let message {
                display.message = message
                controller.cancelCatchUp()
            }
        }
        .onChange(of: scrubbing || panel != nil || sheet != nil || choosingRoute || controller.party?.showing == true) {
            _, interacting in if interacting { controller.cancelCatchUp() }
        }
        .onChange(of: voiceOver) { _, enabled in if enabled { show() } }
        .onChange(of: scenePhase) { _, phase in
            let story = controller.story
            if phase != .active {
                controller.cancelCatchUp()
                restoring = nil
                story.clearExchangeClock()
                story.stopPause()
            }
            let protected = story.engine != nil || story.participating || !story.threads.isEmpty
                || !story.query.isEmpty || story.context != nil || story.loadingContext || story.confirmation != nil
                || story.exchange != nil
            if phase == .background || (phase == .inactive && protected) {
                controller.story.leave(resume: false)
            }
        }
        .onDisappear {
            controller.cancelCatchUp()
            controller.story.stopPause()
            controller.story.leave(resume: false)
        }
        .task(id: allowsStoryPause) {
            guard allowsStoryPause else { controller.story.stopPause(); return }
            // A track, seek or installation can change while still paused.
            // Re-read the local clock. Identical snapshots make no request.
            while !Task.isCancelled {
                controller.story.observePause()
                do { try await Task.sleep(for: .milliseconds(400)) } catch { return }
            }
        }
        .task(id: hideAfter) {
            guard let ticket = hideAfter else { return }
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            if ticket == hideAfter { visible = false }
        }
        .task(id: unsettledExchange) {
            guard unsettledExchange else { return }
            do { try await Task.sleep(for: .seconds(3)) } catch { return }
            unsettledExchange = false
        }
        .task(id: restoring) {
            guard let generation = restoring, let place = controller.originalPlace else { restoring = nil; return }
            let restored = await controller.restore(place, generation: generation)
            guard !Task.isCancelled, restoring == generation else { return }
            restoring = nil
            if !restored, generation == controller.playbackGeneration {
                display.message = "Couldn’t verify your original resume point. Playback hasn’t changed."
            }
        }
        .task(id: visible) {
            while visible, !Task.isCancelled {
                let now = controller.film
                if film != now { film = now }
                // Somebody can have joined from another device.
                if panel == .quality, now?.scale == nil, now?.sources.isEmpty != false { panel = nil }
                try? await Task.sleep(for: .milliseconds(500))
            }
        }
    }

    private var allowsStoryPause: Bool {
        scenePhase == .active && visible && !scrubbing && !choosingRoute && !needsAudioRetry
            && sheet == nil && panel == nil && controller.party?.showing != true
            && !controller.catchingUp && controller.status == .paused && controller.canUseStory
            && controller.story.canSuggest
    }

    /// Only user activity or playback state affects this task. Position
    /// updates are isolated to PlayerTimeline.
    private var hideAfter: Int? {
        guard visible, !controller.story.showing, controller.status == .playing, !scrubbing, !voiceOver, restoring == nil,
              sheet == nil, panel == nil, endingLineup == nil, !choosingRoute, controller.party?.showing != true else { return nil }
        return interaction
    }

    private func show() {
        interaction &+= 1
        visible = true
    }

    private func open(_ other: FilmPanel) { panel = panel == other ? nil : other }

    private var sources: [FilmSource] { film?.sources ?? [] }

    /// A phone held sideways has no room for a list of sources below the buttons.
    private var listTakesTheMiddle: Bool {
        panel == .quality && verticalSize == .compact && !sources.isEmpty && !needsAudioRetry
    }

    private func choose(_ quality: FilmQuality) {
        change("This quality is not available right now.") { try await controller.chooseQuality(quality, generation: $0) }
    }

    private func choose(_ source: FilmSource) {
        change("This source is not available right now.") { try await controller.chooseSource(source.file, generation: $0) }
    }

    /// The film goes on until the server has said how. `trouble`: it did not say why not.
    private func change(_ trouble: String, _ ask: @escaping @MainActor (Int) async throws -> Void) {
        panel = nil
        show()
        let generation = controller.playbackGeneration
        Task {
            do { try await ask(generation) }
            catch LocalMediaError.refused(let message) where generation == controller.playbackGeneration {
                display.message = message
            } catch LocalMediaError.unavailableTrack where generation == controller.playbackGeneration {
                display.message = trouble
            } catch {} // The player shows why it stopped, or something else plays.
        }
    }

    /// Below the header, whether it is there or not.
    private var about: some View {
        ZStack(alignment: .top) {
            if panel == .details, let film {
                FilmDetails(details: film.details) {
                    panel = nil
                    sheet = .details
                }
                .accessibilityAction(.escape) { panel = nil }
                .frame(maxWidth: .infinity, alignment: .trailing)
            } else { corners }
        }
        .padding(.top, 58)
        .padding(.horizontal, 10)
        .frame(maxHeight: .infinity, alignment: .top)
    }

    private var corners: some View {
        PlayerCorners {
            if offersEnding {
                CutOffer(cut: controller.cut)
                    .disabled(scrubbing || choosingRoute)
                    .transition(.opacity.animation(.easeOut(duration: 0.16)))
            }
            if visible, panel == nil, !needsAudioRetry, let place = controller.originalPlace,
               hiddenPlace != controller.playbackGeneration {
                returnButton(place)
            } else if !allowsStoryPause || controller.story.suggestion == nil {
                FilmNote(note: controller.owner.note, controls: visible)
                    .id(controller.playbackGeneration)
                    .allowsHitTesting(false)
            }
            if visible, panel == nil, !needsAudioRetry {
                StopAfterEpisode(controller: controller, interacted: show)
                    .disabled(scrubbing || choosingRoute)
                    .layoutValue(key: PlayerCorners.OnTheRight.self, value: true)
            }
        }
    }

    private var offersEnding: Bool {
        (visible || controller.cut.offering) && panel == nil && !needsAudioRetry && controller.cut.canGoBack
    }

    private func returnButton(_ place: PlaceReturn) -> some View {
        HStack(spacing: 0) {
            Button {
                show()
                restoring = controller.playbackGeneration
            } label: {
                HStack(spacing: 8) {
                    if restoring != nil { ProgressView().tint(.white) }
                    else { Image(systemName: "arrow.uturn.backward") }
                    Text("Return to \(place.label)").monospacedDigit()
                }
                .padding(.leading, 14)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .disabled(restoring != nil || scrubbing || choosingRoute)
            .accessibilityHint("Play from your original resume point.")
            .accessibilityIdentifier("player-return-to-resume")
            Button {
                restoring = nil
                hiddenPlace = controller.playbackGeneration
                show()
            } label: {
                Image(systemName: "xmark")
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("Dismiss original resume point")
        }
        .font(.subheadline.weight(.medium))
        .buttonStyle(.plain)
        .foregroundStyle(.white)
        .background(.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 14))
    }

    @ViewBuilder
    private var content: some View {
        switch controller.status {
        case .failed(let failure):
            PlayerFailurePanel(failure: failure, title: controller.title, canRetry: controller.canRetry,
                               offer: controller.offer, retry: controller.retry, playOffer: controller.playOffer,
                               close: controller.close)
        case .idle, .resolving, .loading:
            VStack(spacing: 12) {
                ProgressView().controlSize(.large).tint(.white).accessibilityLabel("Loading")
                if case .resolving(let copy) = controller.status { Text(copy).font(.callout) }
            }
            .foregroundStyle(.white)
            .padding()
            VStack { header; Spacer() }
        case .buffering, .playing, .paused:
            Color.clear
                .contentShape(Rectangle())
                .ignoresSafeArea()
                .onTapGesture {
                    guard !scrubbing, !voiceOver else { return }
                    if panel != nil { panel = nil; show() }
                    else if visible && !needsAudioRetry { visible = false } else { show() }
                }
                .accessibilityHidden(true)
            if visible || needsAudioRetry {
                controls
            } else if controller.status == .buffering {
                ProgressView().controlSize(.large).tint(.white)
                    .accessibilityLabel("Buffering")
                    .allowsHitTesting(false)
            }
        }
    }

    private var needsAudioRetry: Bool {
        guard controller.status == .paused, let session = controller.owner.sound?.session else { return false }
        return session == .configurationFailed || session == .activationFailed
    }

    private var controls: some View {
        VStack(spacing: 0) {
            header
            if needsAudioRetry {
                Text("Audio could not start. Tap Play to retry.")
                    .font(.callout).multilineTextAlignment(.center)
                    .padding(8).background(.black.opacity(0.8), in: RoundedRectangle(cornerRadius: 10))
                    .allowsHitTesting(false)
            }
            Spacer(minLength: allowsStoryPause ? 44 : 0)
                .frame(maxWidth: .infinity)
                .overlay {
                    if allowsStoryPause, let card = controller.story.suggestion,
                       controller.originalPlace == nil || hiddenPlace == controller.playbackGeneration {
                        StoryPauseView(story: controller.story, card: card)
                            .id(card.id)
                            .padding(.horizontal, 14)
                    } else if controller.catchingUp {
                        ProgressView("Checking Story…").tint(.white)
                    }
                }
            if channelGuest {
                Label("The host controls playback", systemImage: "person.2")
                    .font(.callout.weight(.medium))
                    .padding(12)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
            } else if !listTakesTheMiddle {
                transportWithReplay
                    .disabled(controller.channel?.changing == true)
            }
            Spacer(minLength: 0)
            if controller.engine != nil {
                VStack(spacing: 0) {
                    if panel == .quality, let film {
                        FilmChoices(film: film, low: verticalSize == .compact, pick: choose, choose: choose)
                            .accessibilityAction(.escape) { panel = nil }
                    }
                    PlayerTimeline(controller: controller, scrubbing: $scrubbing, interacted: show)
                        .id(controller.playbackGeneration)
                        .allowsHitTesting(!channelGuest && controller.channel?.changing != true)
                        .disabled(channelGuest || controller.channel?.changing == true)
                    actions
                }
                .padding(.horizontal, 14)
                .padding(.top, 12)
                .padding(.bottom, 4)
                .background {
                    LinearGradient(colors: [.clear, .black.opacity(0.74), .black.opacity(0.9)],
                                   startPoint: .top, endPoint: .bottom)
                        .ignoresSafeArea().allowsHitTesting(false)
                }
                // A list of sources has what the others leave, and scrolls in that.
                .layoutPriority(1)
            }
        }
        .foregroundStyle(.white)
    }

    private var channelGuest: Bool {
        guard let room = controller.party?.room, room.programme?.live != nil else { return false }
        return !room.shared
    }

    private var closeLabel: String {
        guard let programme = controller.party?.room?.programme else { return "Close player" }
        return programme.live == nil ? "Browse and stay in the party" : "Leave channel playback"
    }

    private var header: some View {
        HStack(spacing: 4) {
            button("xmark", closeLabel, action: controller.close)
            VStack(alignment: .leading, spacing: 2) {
                if let session = controller.channel {
                    let guests = controller.party?.state.channelViewers ?? 0
                    Text(guests == 0 ? session.title : "\(session.title) · Hosting · \(guests + 1) watching")
                        .font(.caption).foregroundStyle(GuideInk.accent).lineLimit(1)
                } else if let programme = controller.party?.room?.programme, programme.live != nil {
                    Text(programme.channel ?? "Channel").font(.caption).foregroundStyle(GuideInk.accent).lineLimit(1)
                }
                Text(controller.title).font(.headline).lineLimit(1).accessibilityAddTraits(.isHeader)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .allowsHitTesting(false)
            if controller.status == .buffering {
                ProgressView().tint(.white).accessibilityLabel("Buffering").padding(.horizontal, 6)
                    .allowsHitTesting(false)
            }
            if controller.canUseStory, controller.story.source != nil {
                button("clock.arrow.circlepath", "Story") {
                    panel = nil
                    show()
                    controller.cancelCatchUp()
                    controller.story.present()
                }
                .disabled(scrubbing || choosingRoute || controller.status == .buffering)
                .accessibilityIdentifier("player-story")
            }
            if let store = controller.preferences {
                let locked = store.value(SettingsPreferenceKeys.playerOrientation).locked
                button(locked ? "lock.rotation" : "lock.open",
                       locked ? "Unlock rotation" : "Lock rotation") { display.lock(store) }
            }
            if controller.channel != nil && controller.engine != nil {
                button("list.number", "Channel lineup") { sheet = .lineup }
                    .accessibilityIdentifier("player-channel-lineup")
                    .disabled(controller.channel?.changing == true)
            }
            if controller.channel == nil, let party = controller.party, controller.engine != nil || party.room != nil {
                PlaybackDevicesButton(party: party, interacted: show)
            }
            if controller.engine != nil {
                button("info.circle", "About this playback", on: panel == .details) {
                    // Without an answer from the server there is only what the player says.
                    if film?.details.isEmpty == false { open(.details) } else { sheet = .details }
                }
            }
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background {
            LinearGradient(colors: [.black.opacity(0.86), .clear], startPoint: .top, endPoint: .bottom)
                .ignoresSafeArea().allowsHitTesting(false)
        }
    }

    private var isPlaying: Bool {
        if let room = controller.party?.room { return room.timeline.ratePpm > 0 }
        return controller.status == .playing || controller.status == .buffering
    }

    @ViewBuilder private var transportWithReplay: some View {
        if controller.story.offersExchange, !controller.catchingUp {
            if verticalSize == .compact {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 0) {
                        exchangeButton.frame(width: 104)
                        transport
                        Color.clear.frame(width: 104, height: 1).allowsHitTesting(false)
                    }
                    .frame(minWidth: 512)
                    VStack(spacing: 0) { transport; exchangeButton }
                }
            } else {
                transport
                exchangeButton
            }
        } else {
            transport
        }
    }

    private var exchangeButton: some View {
        let ready = controller.story.exchangeReady && !scrubbing && !choosingRoute &&
            controller.status != .buffering && !needsAudioRetry
        let wait = unsettledExchange || (!ready && controller.status == .paused)
        return Button {
            show()
            panel = nil
            unsettledExchange = !controller.story.replayExchange()
        } label: {
            HStack(spacing: 6) {
                if wait {
                    Text(unsettledExchange ? "Wait for playback" : "Play a little first")
                        .font(.caption.weight(.medium)).lineLimit(2)
                } else {
                    ViewThatFits(in: .horizontal) {
                        Label("Replay exchange", systemImage: "arrow.counterclockwise").fixedSize()
                        Text("Replay").fixedSize()
                        Image(systemName: "arrow.counterclockwise")
                    }
                    .font(.subheadline.weight(.semibold))
                    Text("CC").font(.caption2.bold()).padding(.horizontal, 3)
                        .overlay { RoundedRectangle(cornerRadius: 3).stroke(lineWidth: 1) }
                }
            }
            .padding(.horizontal, 11)
            .frame(minHeight: 36)
            .background(.black.opacity(0.7), in: Capsule())
            .opacity(ready ? 1 : 0.65)
            .frame(minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!ready)
        .keyboardShortcut("r", modifiers: [.shift])
        .accessibilityLabel("Replay exchange with captions")
        .accessibilityHint(ready ? "Replay the last exchange, then return here." : "Play through a line first.")
        .accessibilityIdentifier("player-replay-exchange")
    }

    private var transport: some View {
        let queue = controller.canChangePlayback ? controller.episodes : nil
        let session = controller.channel
        let live = controller.party?.room?.programme?.live
        let hasNeighbours = session?.view?.canPrevious == true || session?.view?.canNext == true ||
            live?.previous == true || live?.next == true
        let generation = controller.playbackGeneration
        return HStack(spacing: 0) {
            if let queue {
                button("backward.end.fill", "Previous episode", size: 48) {
                    controller.jump(to: queue.index - 1, generation: generation)
                }
                .disabled(queue.index == 0)
            } else if let session, hasNeighbours {
                button("backward.end.fill", "Previous title", size: 48) {
                    controller.changeProgramme(.previous, generation: generation)
                }
                .disabled(!session.allows(.previous))
            } else if let live, hasNeighbours {
                button("backward.end.fill", "Previous for everyone", size: 48) {
                    controller.party?.channelStep(previous: true)
                }
                .disabled(!live.previous)
            }
            if controller.engine != nil {
                Spacer(minLength: 4)
                button("gobackward.15", "Back 15 seconds", size: 54) { controller.skip(by: -15) }
                    .accessibilityIdentifier("player-back")
                Spacer(minLength: 4)
            }
            button(isPlaying ? "pause.fill" : "play.fill", isPlaying ? "Pause" : "Play",
                   size: 68, action: controller.togglePlay)
                .accessibilityIdentifier("player-play")
            if controller.engine != nil {
                Spacer(minLength: 4)
                button("goforward.30", "Forward 30 seconds", size: 54) { controller.skip(by: 30) }
                    .accessibilityIdentifier("player-forward")
                Spacer(minLength: 4)
            }
            if let queue {
                button("forward.end.fill", "Next episode", size: 48) {
                    controller.jump(to: queue.index + 1, generation: generation)
                }
                .disabled(queue.index + 1 == queue.entries.count)
            } else if let session, hasNeighbours {
                button("forward.end.fill", "Next title", size: 48) {
                    controller.changeProgramme(.next, generation: generation)
                }
                .disabled(!session.allows(.next))
            } else if let live, hasNeighbours {
                button("forward.end.fill", "Next for everyone", size: 48) {
                    controller.party?.channelStep(previous: false)
                }
                .disabled(!live.next)
            }
        }
        .frame(maxWidth: queue == nil && !hasNeighbours ? 310 : 420)
        .padding(.horizontal, 8)
    }

    private func advance(_ channel: ChannelPlayerSession) -> some View {
        let generation = controller.playbackGeneration
        let label = channel.advanceLabel
        return Button {
            show()
            if channel.endsLineup { endingLineup = generation }
            else { controller.changeProgramme(.skipTurn, generation: generation) }
        } label: {
            ViewThatFits(in: .horizontal) {
                Label(label, systemImage: "forward.fill")
                    .font(.subheadline.weight(.semibold)).fixedSize()
                Image(systemName: "forward.fill").font(.headline)
            }
            .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .disabled(!channel.allows(.skipTurn))
    }

    private var actions: some View {
        HStack(spacing: 0) {
            button("captions.bubble", "Audio and subtitles") { sheet = .tracks }
                .accessibilityIdentifier("player-tracks")
            if film?.scale != nil || !sources.isEmpty {
                Spacer(minLength: 0)
                button("gauge.with.dots.needle.67percent",
                       sources.isEmpty ? "Quality" : film?.scale == nil ? "Source" : "Quality and source",
                       on: panel == .quality) { open(.quality) }
                    .accessibilityIdentifier("player-quality")
            }
            if controller.canChangePlayback {
                Spacer(minLength: 0)
                Button { show(); sheet = .speed } label: {
                    Text(PlayerOptions.rateLabel(controller.owner.rate))
                        .font(.subheadline.weight(.semibold).monospacedDigit())
                        .lineLimit(1).minimumScaleFactor(0.7)
                        .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Playback speed")
                .accessibilityValue(PlayerOptions.rateLabel(controller.owner.rate))
                if let channel = controller.channel, channel.view?.canSkipTurn == true {
                    Spacer(minLength: 0)
                    advance(channel)
                }
                if controller.episodes != nil {
                    Spacer(minLength: 0)
                    button("list.number", "Episodes") { sheet = .episodes }
                }
            } else if let party = controller.party, party.room?.programme != nil {
                Spacer(minLength: 0)
                let live = party.room?.programme?.live != nil
                button(live ? "person.2" : "list.number", live ? "Watching together" : "Watch party queue") {
                    party.panel = live ? .people : .queue
                    party.open()
                }
                .disabled(party.checking || party.state.reconnecting)
            }
            Spacer(minLength: 0)
            button("arrow.up.left.and.arrow.down.right", "Picture size") { sheet = .sizing }
                .accessibilityValue(display.sizing.rawValue)
            if controller.canChangePlayback {
                if controller.engine == .primary ? display.pictureInPicturePossible : controller.owner.localPictureInPictureAvailable {
                    Spacer(minLength: 0)
                    button("pip.enter", "Picture in Picture") {
                        if controller.engine == .primary { display.surface?.startPictureInPicture() }
                        else { controller.owner.startLocalPictureInPicture() }
                    }
                }
                Spacer(minLength: 0)
                PlayerRoutePicker(active: .ferrex(.accent), presented: $choosingRoute)
                    .frame(width: 44, height: 44)
                    .onDisappear { choosingRoute = false }
            }
        }
        .frame(maxWidth: 540)
    }

    private func button(_ image: String, _ label: String, size: CGFloat = 44, on: Bool = false,
                        action: @escaping @MainActor () -> Void) -> some View {
        Button {
            show()
            action()
        } label: {
            Image(systemName: image)
                .font(.system(size: size >= 60 ? 32 : (size >= 54 ? 27 : 19), weight: .semibold))
                .foregroundStyle(on ? .ferrex(.accent) : .white)
                .frame(width: size, height: size)
                .background(.black.opacity(size > 44 ? 0.62 : 0), in: Circle())
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}


/// Says near the end of an episode that the next one is not to begin. It follows the position by itself.
private struct StopAfterEpisode: View {
    let controller: PlayerController
    let interacted: () -> Void

    var body: some View {
        if nearsEnd, controller.cut.canStopHere {
            let on = controller.cut.stopsHere
            Button {
                interacted()
                controller.cut.toggleStop()
            } label: {
                HStack(spacing: 8) {
                    if on { Image(systemName: "checkmark").foregroundStyle(.ferrex(.playAction)) }
                    Text(PlayerCut.stopLabel).lineLimit(1).minimumScaleFactor(0.7)
                }
                .font(.subheadline.weight(.medium))
                .padding(.horizontal, 14)
                .frame(minHeight: 50)
                .background(.black.opacity(0.78), in: RoundedRectangle(cornerRadius: 14))
                .overlay { RoundedRectangle(cornerRadius: 14).stroke(.white.opacity(0.18)) }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.white)
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            .accessibilityAddTraits(on ? .isSelected : [])
            .accessibilityIdentifier("player-stop-after-episode")
        }
    }

    private var nearsEnd: Bool {
        guard let position = controller.position, let duration = position.duration, duration > 0 else { return false }
        return duration - position.seconds <= min(180, duration / 8) || controller.currentMarker?.kind == "ending"
    }
}

/// The channel owns its slot in the lineup. Each item still reports its
/// real decoded position, including a verified end, to the library writer.
private struct ChannelLibraryScreen: View {
    let controller: PlayerController
    let session: ChannelPlayerSession
    let video: CatalogPlayer
    let launch: UUID
    let detail: CatalogDetail?
    let phase: ScenePhase
    /// It goes once the place in it is saved.
    @State private var leaving: ChannelControl?

    private var current: Bool {
        controller.channel === session && session.acceptsLibrary(launch)
            && session.library?.screen.playback === video
    }

    var body: some View {
        VStack {
            HStack {
                Button("Previous") { advance(.previous) }.disabled(!session.allows(.previous))
                Spacer()
                Text(session.title).font(.subheadline).lineLimit(1)
                Spacer()
                Button(session.advanceLabel) { advance(.next) }.disabled(!session.allows(.next))
            }
            CatalogPlayerScreen(player: video, title: detail?.summary.title ?? session.title, phase: phase,
                                notes: detail?.media, privateFolder: false, back: {
                if current { controller.close() }
            }, revoke: {
                guard current else { return }
                // What the viewer chose follows without the last seconds of this place.
                if let leaving, leaving != .ended, session.navigate(leaving, position: video.programmePosition) { return }
                session.lost(video.programmePosition)
            })
        }
        .foregroundStyle(.white).padding().background(Color.black.ignoresSafeArea())
        // Somebody can leave while it waits for the server.
        .disabled(leaving != nil || session.changing && !session.awaitsServer)
        .onChange(of: video.seconds) { _, _ in
            if current && leaving == nil { session.observed(video.programmePosition) }
        }
        .onChange(of: video.ended) { _, ended in
            if ended && current { advance(.ended) }
        }
    }

    private func advance(_ command: ChannelControl) {
        guard current, leaving == nil, !session.changing, command == .ended || session.allows(command) else { return }
        leaving = command
        Task { @MainActor in
            let saved = await video.finish()
            guard current else { return }
            leaving = nil
            if command != .ended { session.navigate(command, position: video.programmePosition) }
            else if saved { session.ended(video.programmePosition) }
            // Nobody knows yet that it was watched.
            else { session.lost(video.programmePosition) }
        }
    }
}
