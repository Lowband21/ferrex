import SwiftUI
import FerrexFoundation

/// A live view of this item's existing owner state. Closing or replacing the
/// item clears it. The native diagnostics recorder alone owns history/export.
struct PlaybackEvidenceView: View {
    let owner: any PlaybackOwnerPort
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                if let engine = owner.engine {
                    Section("Playback") {
                        row("Player", engine == .primary ? "AVPlayer" : "VLCKit")
                        if let readiness = owner.readiness {
                            row("Ready", elapsed(readiness.readyMS))
                            row("Playing", elapsed(readiness.playingMS))
                            row(engine == .primary ? "Layer ready" : "Picture displayed", elapsed(readiness.displayMS))
                        }
                        Text(engine == .primary
                             ? "Times start at Play. Layer ready means a frame is available for display."
                             : "Times start at Play. The first positive VLCKit picture count can include a frame shown while preparing to play.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                    if let sound = owner.sound {
                        Section("Sound") {
                            row("Audio session", session(sound.session))
                            row("Output reported", yesNo(sound.outputPresent))
                            row("System volume", volume(sound.outputVolumeZero))
                            row("Player muted", yesNo(sound.muted))
                            row("Player volume", volume(sound.playerVolumeZero))
                            row("Audio tracks", tracks(sound.tracks))
                            row("Selection", selection(sound.selection))
                            if engine == .primary { row("Audio track enabled", yesNo(sound.itemTrackEnabled)) }
                            if sound.recovery != .none { row("Selection retry", recovery(sound.recovery)) }
                            row("Decoded audio", counter(sound.decoded))
                            row("Played buffers", counter(sound.playedBuffers))
                            Text("Only a listener can confirm sound. A selected track or advancing counter can carry silence.")
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                } else {
                    Text("No player is active.")
                }
            }
            .onAppear { owner.refreshPlaybackSound() }
            .navigationTitle("Playback details")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Refresh") { owner.refreshPlaybackSound() }
                }
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
    }

    private func row(_ label: String, _ value: String) -> some View {
        LabeledContent(label) { Text(verbatim: value).multilineTextAlignment(.trailing) }
    }

    private func elapsed(_ value: UInt32?) -> String {
        value.map { $0 == 600_000 ? "10 min or more" : "\($0) ms" } ?? "Not observed"
    }
    private func yesNo(_ value: Bool?) -> String { value.map { $0 ? "Yes" : "No" } ?? "Unknown" }
    private func volume(_ zero: Bool?) -> String { zero.map { $0 ? "Zero" : "Above zero" } ?? "Unknown" }

    private func session(_ value: PlaybackSound.Session) -> String {
        switch value {
        case .idle: "Inactive"
        case .activated: "Activation succeeded"
        case .activationFailed: "Activation failed"
        case .configurationFailed: "Configuration failed"
        case .interrupted: "Interrupted"
        case .reset: "Media services reset"
        }
    }
    private func tracks(_ value: PlaybackSound.Tracks) -> String {
        switch value {
        case .unknown: "Unknown"
        case .absent: "None reported"
        case .present: "Present, support unknown"
        case .playable: "Playable"
        case .unsupported: "Unsupported"
        case .inspectionFailed: "Inspection failed"
        }
    }
    private func selection(_ value: PlaybackSound.Selection) -> String {
        switch value {
        case .unknown: "Unknown"
        case .unselected: "None selected"
        case .selected: "Selected"
        case .disabled: "Disabled"
        case .unsupported: "Unsupported selection"
        }
    }
    private func recovery(_ value: PlaybackSound.Recovery) -> String {
        switch value {
        case .none: "None"
        case .requested: "Requested"
        case .confirmed: "Confirmed"
        case .failed: "Failed or unconfirmed"
        }
    }
    private func counter(_ value: PlaybackSound.Counter) -> String {
        switch value {
        case .unknown: "Not reported"
        case .zero: "Zero"
        case .positive: "Nonzero"
        case .advancing: "Increasing"
        case .unchanged: "Unchanged"
        case .reset: "Counter reset"
        }
    }
}
