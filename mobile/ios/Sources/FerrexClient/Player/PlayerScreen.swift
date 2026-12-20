import AVFoundation
import SwiftUI
import UIKit
import FerrexFoundation

/// The full-screen player: the engine's surface, Rust's resolving copy, the
/// transport controls (play and pause, back 10 s and forward 30 s as
/// Android's player, a scrubber that seeks on release and shows the player's
/// own position), a buffering indicator and the failure panel. Controls hide
/// after a few seconds of playing; a tap brings them back.
struct PlayerScreen: View {
    let controller: PlayerController
    @State private var controlsVisible = true
    @State private var scrub: Double?
    @State private var showsEvidence = false

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            PlayerSurface(engine: controller.engine, owner: controller.owner)
                .ignoresSafeArea()
                .accessibilityHidden(true)
            content
            if let party = controller.party { WatchPartyStatus(party: party) }
        }
        .contentShape(Rectangle())
        .onTapGesture { controlsVisible.toggle() }
        .statusBarHidden(!controlsVisible)
        .watchPartySheet(controller.party, player: true)
        .sheet(isPresented: $showsEvidence) { PlaybackEvidenceView(owner: controller.owner) }
        .task(id: hideKey) {
            guard controlsVisible, controller.status == .playing, scrub == nil, controller.party?.showing != true else { return }
            try? await Task.sleep(for: .seconds(4))
            if !Task.isCancelled { controlsVisible = false }
        }
    }

    /// Restarts the hide timer whenever what the controls show changes.
    private var hideKey: String { "\(controlsVisible)-\(controller.status)-\(scrub != nil)-\(controller.party?.showing == true)" }

    @ViewBuilder
    private var content: some View {
        switch controller.status {
        case .failed(let failure):
            PlayerFailurePanel(failure: failure, title: controller.title, canRetry: controller.canRetry,
                               retry: { controller.retry() }, close: { controller.close() })
        case .resolving(let copy):
            VStack(spacing: 16) {
                header
                Spacer()
                ProgressView().controlSize(.large).tint(.white)
                Text(copy).font(.callout).foregroundStyle(.white.opacity(0.85))
                Spacer()
            }
            .padding()
        default:
            ZStack {
                if controller.status == .loading || controller.status == .buffering {
                    ProgressView().controlSize(.large).tint(.white)
                        .accessibilityLabel("Loading")
                }
                if controlsVisible || needsAudioRetry { controls }
                if needsAudioRetry {
                    VStack {
                        Text("Audio could not start. Tap Play to retry.")
                            .multilineTextAlignment(.center)
                            .padding(10)
                            .background(.black.opacity(0.8), in: RoundedRectangle(cornerRadius: 10))
                            .foregroundStyle(.white)
                            .padding(.top, 80)
                        Spacer()
                    }
                    .allowsHitTesting(false)
                }
            }
        }
    }

    // The controls may have hidden before an automatic resume was refused.
    private var needsAudioRetry: Bool {
        guard controller.status == .paused, let session = controller.owner.sound?.session else { return false }
        return session == .configurationFailed || session == .activationFailed
    }

    private var header: some View {
        HStack(spacing: 12) {
            Button { controller.close() } label: {
                Image(systemName: "xmark")
                    .font(.title3.weight(.semibold))
                    .frame(width: 44, height: 44)
            }
            .accessibilityLabel(controller.party?.room?.programme == nil ? "Close player" : "Browse and stay in the party")
            Text(controller.title)
                .font(.headline)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            Spacer()
            if let party = controller.party, controller.engine != nil || party.room != nil {
                ShellIconButton(symbol: party.room == nil ? "person.2" : "person.2.fill",
                                label: "Watch party", action: party.open)
                    .accessibilityIdentifier("watch-party-open")
            }
            if controller.engine != nil {
                Button { showsEvidence = true } label: {
                    Image(systemName: "waveform.circle")
                        .font(.title2)
                        .frame(width: 44, height: 44)
                }
                .accessibilityLabel("Playback details")
            }
        }
        .foregroundStyle(.white)
    }

    private var controls: some View {
        VStack(spacing: 0) {
            header
                .padding(.horizontal)
                .padding(.top, 8)
                .background(LinearGradient(colors: [.black.opacity(0.7), .clear], startPoint: .top, endPoint: .bottom))
            Spacer()
            HStack(spacing: 48) {
                Button { controller.skip(by: -10) } label: {
                    Image(systemName: "gobackward.10").font(.title)
                }
                .accessibilityLabel("Back 10 seconds")
                Button { controller.togglePlay() } label: {
                    Image(systemName: isPlaying ? "pause.fill" : "play.fill").font(.system(size: 44))
                }
                .accessibilityLabel(Text(verbatim: isPlaying ? "Pause" : "Play"))
                Button { controller.skip(by: 30) } label: {
                    Image(systemName: "goforward.30").font(.title)
                }
                .accessibilityLabel("Forward 30 seconds")
            }
            .foregroundStyle(.white)
            .opacity(controller.status == .loading ? 0 : 1)
            Spacer()
            scrubber
                .padding(.horizontal)
                .padding(.bottom, 12)
                .background(LinearGradient(colors: [.clear, .black.opacity(0.7)], startPoint: .top, endPoint: .bottom))
        }
    }

    private var isPlaying: Bool {
        if let room = controller.party?.room { return room.timeline.ratePpm > 0 }
        return controller.status == .playing || controller.status == .buffering
    }

    private var scrubber: some View {
        let duration = controller.position?.duration ?? 0
        let shown = scrub ?? controller.position?.seconds ?? 0
        return VStack(spacing: 4) {
            Slider(value: Binding(get: { min(shown, max(duration, 1)) }, set: { scrub = $0 }),
                   in: 0...max(duration, 1),
                   onEditingChanged: { editing in
                       guard !editing, let target = scrub else { return }
                       controller.seek(to: target)
                       scrub = nil
                   })
                .tint(.white)
                .disabled(duration <= 0)
                .accessibilityLabel("Position")
                .accessibilityValue("\(PlayerClock.label(shown)) of \(PlayerClock.label(duration))")
            HStack {
                Text(PlayerClock.label(shown))
                Spacer()
                Text("-" + PlayerClock.label(max(0, duration - shown)))
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(.white.opacity(0.85))
            .accessibilityHidden(true)
        }
    }
}

/// Why playback stopped, with Retry when it can help and Close.
struct PlayerFailurePanel: View {
    let failure: PlayerFailure
    let title: String
    let canRetry: Bool
    let retry: () -> Void
    let close: () -> Void

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: "exclamationmark.triangle")
                .font(.largeTitle)
                .accessibilityHidden(true)
            if !title.isEmpty {
                Text(title).font(.headline).multilineTextAlignment(.center)
            }
            Text(failure.message)
                .font(.body)
                .multilineTextAlignment(.center)
                .foregroundStyle(.white.opacity(0.85))
            HStack(spacing: 16) {
                if canRetry {
                    Button("Retry", action: retry)
                        .buttonStyle(.borderedProminent)
                }
                Button("Close", action: close)
                    .buttonStyle(.bordered)
            }
        }
        .foregroundStyle(.white)
        .padding(32)
        .frame(maxWidth: 480)
    }
}

/// The engine's own surface: an `AVPlayerLayer` for AVPlayer, or the local
/// decoder's view (its CoreMedia sample-buffer output), never both.
struct PlayerSurface: UIViewRepresentable {
    let engine: NativePlaybackEngine?
    let owner: any PlaybackOwnerPort

    func makeUIView(context: Context) -> PlayerSurfaceView { PlayerSurfaceView() }

    func updateUIView(_ view: PlayerSurfaceView, context: Context) {
        view.show(engine: engine, owner: owner)
    }

    static func dismantleUIView(_ view: PlayerSurfaceView, coordinator: ()) {
        view.detach()
    }
}

final class PlayerSurfaceView: UIView {
    private let playerLayer = AVPlayerLayer()
    private weak var hosted: UIView?
    private weak var owner: (any PlaybackOwnerPort)?
    private var displayObservation: NSKeyValueObservation?
    private var binding = UUID()

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        playerLayer.videoGravity = .resizeAspect
        layer.addSublayer(playerLayer)
    }

    required init?(coder: NSCoder) {
        nil
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        playerLayer.frame = bounds
        hosted?.frame = bounds
    }

    func detach() {
        binding = UUID()
        displayObservation?.invalidate()
        displayObservation = nil
        playerLayer.player = nil
        owner = nil
        if let hosted, hosted.superview === self { hosted.removeFromSuperview() }
        hosted = nil
    }

    func show(engine: NativePlaybackEngine?, owner: any PlaybackOwnerPort) {
        if engine == .local {
            if playerLayer.player != nil { detach() }
            let local = owner.localSurface
            if local.superview !== self {
                local.removeFromSuperview()
                local.frame = bounds
                local.autoresizingMask = [.flexibleWidth, .flexibleHeight]
                addSubview(local)
            }
            hosted = local
        } else if engine == .primary {
            guard self.owner !== owner || playerLayer.player !== owner.player else { return }
            detach()
            self.owner = owner
            playerLayer.player = owner.player
            let active = binding
            displayObservation = playerLayer.observe(\.isReadyForDisplay, options: [.initial, .new]) { [weak self] _, _ in
                Task { @MainActor [weak self] in
                    guard let self, self.binding == active, self.playerLayer.isReadyForDisplay,
                          let owner = self.owner, self.playerLayer.player === owner.player,
                          let item = owner.player.currentItem else { return }
                    owner.primaryDisplayReady(item)
                }
            }
        } else {
            detach()
        }
    }
}
