import AVFoundation
import SwiftUI
import FerrexDesign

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

struct CatalogPlayerScreen: View {
    let player: CatalogPlayer
    let title: String
    let phase: ScenePhase
    let back: @MainActor () -> Void
    let revoke: @MainActor () -> Void
    @State private var scrubbing: Double?

    var body: some View {
        VStack(spacing: 12) {
            Text(title).font(.headline).lineLimit(2)
            Group {
                if player.playback.video {
                    CatalogVideoLayer(engine: player.engine)
                } else {
                    Image(systemName: "waveform").font(.system(size: 56))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay {
                if !player.ready && player.errorMessage == nil { ProgressView() }
            }
            HStack {
                Text(clock(scrubbing ?? player.seconds))
                if player.duration > 0 {
                    Slider(value: Binding(get: { min(player.duration, scrubbing ?? player.seconds) },
                                          set: { scrubbing = $0 }),
                           in: 0...player.duration) { moving in
                        if !moving, let value = scrubbing { player.seek(value); scrubbing = nil }
                    }
                    .tint(.ferrex(.progress))
                    .accessibilityLabel("Position")
                    Text(clock(player.duration))
                }
            }
            .monospacedDigit()
            .disabled(!player.ready || player.leaving || player.writer.uncertain)
            HStack(spacing: 32) {
                Button { player.seek(max(0, player.seconds - 10)) } label: {
                    Label("Back ten seconds", systemImage: "gobackward.10")
                }
                Button { player.playing ? player.pause() : player.play() } label: {
                    Label(player.playing ? "Pause" : "Play", systemImage: player.playing ? "pause.fill" : "play.fill")
                }
                Button { player.seek(player.seconds + 10) } label: {
                    Label("Forward ten seconds", systemImage: "goforward.10")
                }
            }
            .labelStyle(.iconOnly).font(.title).buttonStyle(.bordered)
            .disabled(!player.ready || player.leaving || player.writer.uncertain)
            HStack {
                Button(player.leaving ? "Saving…" : player.writer.uncertain ? "Retry save" : "Save and back") {
                    Task { if await player.finish() { back() } }
                }.buttonStyle(.ferrexFilled)
                if player.writer.uncertain { Button("Leave without saving", action: back) }
            }
            .disabled(player.leaving)
        }
        .padding()
        .preferredColorScheme(.dark)
        .background(Color.black.ignoresSafeArea())
        .onChange(of: phase, initial: true) { _, new in player.sceneActive(new == .active) }
        .ferrexFeedback(feedback, toastEdge: .top)
        .task { await player.run(revoke) }
        .onDisappear { player.stop() }
        .privacySensitive()
    }

    private var feedback: [FerrexFeedback] {
        var reports: [FerrexFeedback] = []
        if let error = player.errorMessage {
            reports.append(FerrexFeedback("Playback", error, kind: player.playing ? .warningToast : .alert))
        }
        if player.writer.uncertain {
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
