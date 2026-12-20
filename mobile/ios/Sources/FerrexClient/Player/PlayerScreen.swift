import SwiftUI
import FerrexDesign
import FerrexConnectFfi
import FerrexFoundation

/// The picture recognizer is a sibling behind the controls. A button, a
/// sheet or a thumb drag never also toggles visibility.
struct PlayerScreen: View {
    let controller: PlayerController
    @State private var display = PlayerDisplay()
    @State private var visible = true
    @State private var scrubbing = false
    @State private var choosingRoute = false
    @State private var sheet: PlayerSheet?
    @State private var interaction = 0
    @State private var endingLineup: Int?
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            PlayerSurface(controller: controller, display: display)
                .ignoresSafeArea()
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            content
            if controller.channel == nil, let party = controller.party { WatchPartyStatus(party: party) }
        }
        .tint(.ferrex(.accent))
        .statusBarHidden(!visible)
        .persistentSystemOverlays(visible ? .automatic : .hidden)
        .watchPartySheet(controller.channel == nil ? controller.party : nil, player: true)
        .sheet(item: $sheet) { choice in
            PlayerOptions(choice: choice, controller: controller, display: display,
                          generation: controller.playbackGeneration)
        }
        .alert("Playback", isPresented: Binding(get: { display.message != nil }, set: { if !$0 { display.message = nil } })) {
            Button("OK", role: .cancel) {}
        } message: { Text(display.message ?? "") }
        .confirmLineupEnd($endingLineup, controller: controller)
        .onChange(of: controller.playbackGeneration) { _, _ in
            endingLineup = nil
            sheet = nil
            scrubbing = false
            choosingRoute = false
            show()
        }
        .onChange(of: controller.status) { _, status in
            if status != .playing && status != .buffering { show() }
            if case .failed = status { sheet = nil }
        }
        .onChange(of: voiceOver) { _, enabled in if enabled { show() } }
        .task(id: hideAfter) {
            guard let ticket = hideAfter else { return }
            do { try await Task.sleep(for: .seconds(4)) } catch { return }
            if ticket == hideAfter { visible = false }
        }
    }

    /// Only user activity or playback state affects this task. Position
    /// updates are isolated to PlayerTimeline.
    private var hideAfter: Int? {
        guard visible, controller.status == .playing, !scrubbing, !voiceOver,
              sheet == nil, endingLineup == nil, !choosingRoute, controller.party?.showing != true,
              display.message == nil else { return nil }
        return interaction
    }

    private func show() {
        interaction &+= 1
        visible = true
    }

    @ViewBuilder
    private var content: some View {
        switch controller.status {
        case .failed(let failure):
            PlayerFailurePanel(failure: failure, title: controller.title, canRetry: controller.canRetry,
                               retry: controller.retry, close: controller.close)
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
                    if visible && !needsAudioRetry { visible = false } else { show() }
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
            Spacer(minLength: 0)
            transport
                .disabled(controller.channel?.changing == true)
            Spacer(minLength: 0)
            if controller.engine != nil {
                VStack(spacing: 0) {
                    PlayerTimeline(controller: controller, scrubbing: $scrubbing, interacted: show)
                        .id(controller.playbackGeneration)
                        .allowsHitTesting(controller.channel?.changing != true)
                        .disabled(controller.channel?.changing == true)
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
            }
        }
        .foregroundStyle(.white)
    }

    private var header: some View {
        HStack(spacing: 4) {
            button("xmark", controller.party?.room?.programme == nil ? "Close player" : "Browse and stay in the party",
                   action: controller.close)
            VStack(alignment: .leading, spacing: 2) {
                if let session = controller.channel {
                    Text(session.title).font(.caption).foregroundStyle(GuideInk.accent).lineLimit(1)
                }
                Text(controller.title).font(.headline).lineLimit(1).accessibilityAddTraits(.isHeader)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .allowsHitTesting(false)
            if controller.status == .buffering {
                ProgressView().tint(.white).accessibilityLabel("Buffering").padding(.horizontal, 6)
                    .allowsHitTesting(false)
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
                button(party.room == nil ? "person.2" : "person.2.fill", "Watch party", action: party.open)
                    .accessibilityIdentifier("watch-party-open")
            }
            if controller.engine != nil {
                button("waveform.circle", "Playback details") { sheet = .details }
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

    private var transport: some View {
        let queue = controller.canChangePlayback ? controller.episodes : nil
        let session = controller.channel
        let hasNeighbours = session?.view?.canPrevious == true || session?.view?.canNext == true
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
                button("list.number", "Watch party queue") {
                    party.panel = .queue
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
                PlayerRoutePicker(presented: $choosingRoute)
                    .frame(width: 44, height: 44)
                    .onDisappear { choosingRoute = false }
            }
        }
        .frame(maxWidth: 540)
    }

    private func button(_ image: String, _ label: String, size: CGFloat = 44,
                        action: @escaping @MainActor () -> Void) -> some View {
        Button {
            show()
            action()
        } label: {
            Image(systemName: image)
                .font(.system(size: size >= 60 ? 32 : (size >= 54 ? 27 : 19), weight: .semibold))
                .frame(width: size, height: size)
                .background(.black.opacity(size > 44 ? 0.62 : 0), in: Circle())
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
    }
}
