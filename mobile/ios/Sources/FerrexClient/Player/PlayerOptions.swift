import AVKit
import SwiftUI
import UIKit
import FerrexDesign
import FerrexFoundation

enum PlayerSheet: String, Identifiable {
    case tracks = "Audio and subtitles"
    case speed = "Playback speed"
    case episodes = "Episodes"
    case lineup = "Channel lineup"
    case sizing = "Picture size"
    case details = "Playback details"
    var id: Self { self }
}

struct PlayerOptions: View {
    let choice: PlayerSheet
    let controller: PlayerController
    let display: PlayerDisplay
    let generation: Int
    @Environment(\.dismiss) private var dismiss

    static func rateLabel(_ rate: Float) -> String {
        rate.formatted(.number.precision(.fractionLength(0...2))) + "×"
    }

    var body: some View {
        if choice == .details {
            PlaybackEvidenceView(owner: controller.owner)
        } else {
            NavigationStack {
                contents
                    .ferrexPageTitle(choice.rawValue)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
                    }
            }
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
    }

    @ViewBuilder
    private var contents: some View {
        switch choice {
        case .tracks:
            PlayerTracks(owner: controller.owner) {
                if generation == controller.playbackGeneration, controller.status == .playing {
                    controller.story.markInteraction()
                }
            }
        case .speed:
            FerrexList {
                ForEach([Float(0.5), 0.75, 1, 1.25, 1.5, 1.75, 2], id: \.self) { rate in
                    PlayerChoice(label: Self.rateLabel(rate), selected: rate == controller.owner.rate) {
                        controller.setRate(rate, generation: generation)
                        dismiss()
                    }
                }
            }
        case .lineup:
            if let session = controller.channel, generation == controller.playbackGeneration {
                PlayerChannelLineup(controller: controller, session: session, generation: generation)
                    .id(session.lineupRevision)
            }
        case .episodes:
            if let queue = controller.episodes {
                ScrollViewReader { proxy in
                    FerrexList {
                        ForEach(queue.entries.indices, id: \.self) { index in
                            let episode = queue.entries[index]
                            PlayerChoice(label: episode.title, detail: episode.number, selected: index == queue.index) {
                                dismiss()
                                controller.jump(to: index, generation: generation)
                            }
                            if index == queue.index, generation == controller.playbackGeneration, controller.cut.canStopHere {
                                Toggle(PlayerCut.stopLabel, isOn: Binding(get: { controller.cut.stopsHere },
                                                                          set: { _ in controller.cut.toggleStop() }))
                                    .toggleStyle(.ferrex)
                            }
                        }
                    }
                    .listBackToTop()
                    .onAppear { proxy.scrollTo(queue.index, anchor: .center) }
                }
            }
        case .sizing:
            FerrexList {
                ForEach(PlayerSizing.allCases, id: \.self) { mode in
                    PlayerChoice(label: mode.rawValue, selected: display.sizing == mode) {
                        display.sizing = mode
                        dismiss()
                    }
                }
            }
        case .details: EmptyView()
        }
    }
}

private struct PlayerTracks: View {
    let owner: any PlaybackOwnerPort
    let didSelect: () -> Void
    @State private var tracks: NativePlaybackTracks?
    @State private var error: String?
    @State private var attempt = 0
    @State private var changing = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        FerrexList {
            if let tracks {
                Section("Audio") {
                    if tracks.audio.isEmpty {
                        Text("No alternate audio tracks").foregroundStyle(.secondary)
                    }
                    rows(tracks.audio, audio: true)
                }
                Section("Subtitles") {
                    if tracks.subtitles.isEmpty {
                        Text("No subtitles available").foregroundStyle(.secondary)
                    } else if tracks.canDisableSubtitles {
                        PlayerChoice(label: "Off", selected: !tracks.subtitles.contains(where: \.selected)) {
                            choose(.subtitle(nil))
                        }
                    }
                    rows(tracks.subtitles, audio: false)
                }
            } else if error == nil {
                ProgressView("Loading tracks…")
            } else {
                Button("Reload tracks") { attempt += 1 }
            }
        }
        .disabled(changing)
        .overlay { if changing { ProgressView() } }
        .ferrexFeedback(error.map { message in
            FerrexFeedback("Audio and subtitles", message, kind: .warningToast,
                           action: FerrexStatusAction("Try again") { attempt += 1 })
        })
        .task(id: attempt) {
            self.error = nil
            do { tracks = try await owner.playbackTracks() }
            catch { if !Task.isCancelled { self.error = "Tracks are unavailable right now." } }
        }
    }

    private func rows(_ choices: [NativePlaybackTrack], audio: Bool) -> some View {
        ForEach(choices, id: \.id) { track in
            let detail = [track.language, track.channels.map { "\($0) channels" }].compactMap { $0 }.joined(separator: " · ")
            PlayerChoice(label: track.name, detail: detail, selected: track.selected) {
                choose(audio ? .audio(track.id) : .subtitle(track.id))
            }
        }
    }

    private func choose(_ choice: NativePlaybackTracks.Selection) {
        guard let tracks, !changing else { return }
        changing = true
        Task {
            defer { changing = false }
            do {
                try await owner.selectTrack(choice, generation: tracks.generation)
                didSelect()
                dismiss()
            } catch LocalMediaError.refused(let message) {
                self.error = message
            } catch LocalMediaError.unavailableTrack {
                self.error = "That track is not available right now."
            } catch {
                self.error = "That track is no longer available."
            }
        }
    }
}

struct PlayerChoice: View {
    let label: String
    var detail = ""
    let selected: Bool
    let action: () -> Void
    /// Above and below a choice, so that its details stay closer to its own name than to the next one, however large the text is.
    @ScaledMetric(relativeTo: .caption) private var gap: CGFloat = 2.5

    var body: some View {
        Button(action: action) {
            HStack {
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: label).foregroundStyle(.primary)
                    if !detail.isEmpty { Text(verbatim: detail).font(.caption).foregroundStyle(.secondary) }
                }
                Spacer()
                if selected { Image(systemName: "checkmark").foregroundStyle(.ferrex(.accent)) }
            }
            .padding(.vertical, gap).frame(minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// System output routes only. Never give a receiver a file URL, a ticket,
/// or an AVPlayer configured for external video playback.
struct PlayerRoutePicker: UIViewRepresentable {
    let active: Color
    @Binding var presented: Bool

    @MainActor
    final class Coordinator: NSObject, AVRoutePickerViewDelegate {
        let presented: Binding<Bool>
        init(_ presented: Binding<Bool>) { self.presented = presented }
        nonisolated func routePickerViewWillBeginPresentingRoutes(_ routePickerView: AVRoutePickerView) {
            Task { @MainActor [weak self] in self?.presented.wrappedValue = true }
        }
        nonisolated func routePickerViewDidEndPresentingRoutes(_ routePickerView: AVRoutePickerView) {
            Task { @MainActor [weak self] in self?.presented.wrappedValue = false }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator($presented) }
    func makeUIView(context: Context) -> AVRoutePickerView {
        let picker = AVRoutePickerView()
        picker.delegate = context.coordinator
        picker.tintColor = .white
        picker.prioritizesVideoDevices = false
        return picker
    }
    func updateUIView(_ picker: AVRoutePickerView, context: Context) {
        picker.activeTintColor = UIColor(active)
    }
}
