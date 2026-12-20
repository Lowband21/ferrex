import SwiftUI
import FerrexConnectFfi
import FerrexFoundation

/// A local choice still goes through Rust and the server before a player can
/// open. Electing to take over another device always needs confirmation.
struct GuideAction: Equatable {
    let command: ChannelTune
    let label: String
    let confirmation: String?

    // A confirmation belongs to exactly one server snapshot.
    private let target: ChannelCard
    private let selection: ChannelModeView
    let updated: Bool

    init?(_ card: ChannelCard, mode: ChannelModeView?, programme: ChannelSessionProgramme?, takeover: Bool,
          updated: Bool = false, skip: ChannelTune? = nil) {
        guard let mode, let programme, !card.unavailable, !card.archived,
              programme.session.channelId == card.id, programme.session.kind == card.kind,
              mode.sessions.contains(programme.session) else { return nil }
        target = card
        selection = mode
        self.updated = updated
        let session = programme.session
        if let skip {
            guard !updated, session.phase == .needsAttention, mode.active == card.id, mode.onThisDevice else { return nil }
            command = skip
            switch skip {
            case .skipTitle:
                let last = card.kind == .finite && programme.remaining.isEmpty
                label = last ? "Skip last title" : "Skip title"
                confirmation = last
                    ? "Skipping ends this lineup without marking the title as watched."
                    : "Skip this title without marking it as watched and play the next available title."
            case .skipTurn where card.kind == .personal:
                label = "Next turn"
                confirmation = "Leave this unfinished turn for later and play the next available turn."
            default: return nil
            }
            return
        }
        if updated {
            guard card.kind == .finite, mode.active == nil, card.revision > session.definitionRevision,
                  session.phase == .paused || session.phase == .exhausted else { return nil }
            command = .start
            label = "Start updated lineup"
            confirmation = session.phase == .paused && !programme.canMoveFirst ?
                "Starting this order replaces your current lineup and saved place. Cancel to keep watching the current one." :
                "Start with the first title in this saved order."
            return
        }
        let other = mode.active != nil && !mode.onThisDevice
        let changing = mode.active != nil && mode.active != card.id
        if other || changing {
            let outgoing = mode.sessions.first { $0.channelId == mode.active }
            if changing && !other && outgoing?.kind == card.kind {
                command = .switch
                label = "Switch channel"
                confirmation = nil
            } else {
                guard takeover else { return nil }
                command = .takeOver
                label = other ? "Play on this iPhone" : "Switch channel"
                confirmation = other ?
                    "Playing here will stop channel playback on the other device." :
                    "Switching will stop the selected channel and keep its last saved position."
            }
        } else if session.phase == .exhausted {
            command = .start
            label = "Play again"
            confirmation = "The lineup will start again at the first title."
        } else if programme.canMoveFirst || (card.kind == .personal && programme.current == nil && session.phase != .needsAttention) {
            command = .start
            label = session.phase == .waiting ? "Check for episodes" : "Play channel"
            confirmation = nil
        } else {
            command = .resume
            label = session.phase == .needsAttention ? "Retry programme" : "Resume"
            confirmation = nil
        }
    }
}

struct GuidePlaybackControls: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let selection: ChannelSelection
    let navigator: PhoneShellBrowseNavigator
    let busy: Bool
    let refresh: () -> Void
    @Environment(PlayerController.self) private var player: PlayerController?
    @State private var confirm: GuideAction?
    @State private var message: String?
    @State private var review: LineupReview?
    @State private var accepted: LineupReview?
    @State private var releasing = false
    private var card: ChannelCard { selection.detail.card }
    private var selectedHere: Bool { directory.mode?.active == card.id && directory.mode?.onThisDevice == true }
    private var action: GuideAction? {
        GuideAction(card, mode: directory.mode, programme: selection.programme, takeover: directory.client.support().takeover)
    }

    private var skips: [GuideAction] {
        guard let mode = directory.mode, let choice = selection.skip else { return [] }
        return choice.actions(mode: mode).compactMap { action in
            GuideAction(card, mode: mode, programme: selection.programme, takeover: false, skip: action)
        }
    }

    private var update: GuideAction? {
        guard !selection.detail.programme.isEmpty else { return nil }
        return GuideAction(card, mode: directory.mode, programme: selection.programme, takeover: false, updated: true)
    }

    private func showReview(_ choice: GuideAction) {
        accepted = nil
        review = LineupReview(visit: directory.visit, choice: choice, detail: selection.detail)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let action, let player {
                let reviewFirst = action.command == .start && update != nil
                Button {
                    if reviewFirst, let update { showReview(update) }
                    else if action.confirmation == nil { start(action) }
                    else { confirm = action }
                } label: {
                    Label(reviewFirst ? "Review updated lineup" : action.label, systemImage: reviewFirst ? "list.number" : "play.fill")
                        .fontWeight(.semibold)
                        .frame(maxWidth: .infinity, minHeight: 32)
                }
                .buttonStyle(.borderedProminent)
                .tint(ShellPalette.accent)
                .foregroundStyle(ShellPalette.canvas)
                .disabled(!player.canTune)
                ForEach(skips, id: \.command) { skip in
                    Button(skip.label, systemImage: skip.command == .skipTitle ? "forward.end.fill" : "arrow.triangle.2.circlepath") {
                        confirm = skip
                    }
                        .frame(minHeight: 44).disabled(!player.canTune)
                }
                if !reviewFirst, let update {
                    Button("Review updated lineup", systemImage: "list.number") { showReview(update) }
                        .frame(minHeight: 44).disabled(!player.canTune)
                }
                if !player.canTune && player.channel == nil {
                    Text(player.party?.room != nil ? "Leave the watch party to play a channel." : "Playback is unavailable right now. Check your connection and try again.").font(.callout)
                }
            } else {
                Text("Refresh to check channel playback on this device.").font(.callout)
                Button("Refresh channel", action: refresh)
            }
            if selectedHere {
                Button("Exit channel", systemImage: "rectangle.portrait.and.arrow.right", action: exit)
                    .frame(minHeight: 44).disabled(player?.channel != nil)
            }
            if releasing { ProgressView("Updating channel…") }
            if let message { Text(message).font(.callout) }
        }
        .disabled(busy || releasing)
        .sheet(item: $review, onDismiss: startReviewedLineup) { presented in
            UpdatedLineupReview(features: features, directory: directory, review: presented) {
                accepted = presented
                review = nil
            }
        }
        .confirmationDialog(confirm?.label ?? "Play channel", isPresented: Binding(
            get: { confirm != nil }, set: { if !$0 { confirm = nil } }), titleVisibility: .visible, presenting: confirm) { choice in
                Button(choice.label) { start(choice) }
        } message: { choice in
            Text(choice.confirmation ?? "")
        }
    }

    private func startReviewedLineup() {
        guard let accepted else { return }
        self.accepted = nil
        guard accepted.visit == directory.visit, accepted.detail.card == card, accepted.detail.programme == selection.detail.programme else {
            message = "The lineup changed. Review it again."
            return
        }
        start(accepted.choice)
    }

    private func start(_ choice: GuideAction) {
        let skipping = choice.command == .skipTitle || choice.command == .skipTurn
        let expected = skipping ? skips.first(where: { $0.command == choice.command }) : (choice.updated ? update : action)
        guard let player, features.session == directory.session, choice == expected,
              !busy, !releasing else {
            message = "Playback changed. Check the latest programme."
            return
        }
        let port = LiveChannelPlayback(features: features, directory: directory, card: card,
                                       skip: skipping ? selection.skip : nil)
        message = nil
        if !player.playChannel(choice.command, title: card.title, caller: navigator.caller, port: port) {
            message = "Couldn’t open the player. Refresh and try again."
        }
    }

    private func exit() {
        guard !busy, !releasing, selectedHere, features.session == directory.session, player?.channel == nil else { return }
        releasing = true
        message = nil
        Task { @MainActor in
            defer { releasing = false }
            do {
                let port = LiveChannelPlayback(features: features, directory: directory, card: card)
                _ = try await port.tune(.exit)
                if features.session == directory.session { refresh() }
            } catch {
                message = "Exit couldn’t be confirmed. Refresh to check which channel is selected."
            }
        }
    }
}

private struct LineupReview: Identifiable {
    let id = UUID()
    let visit: UUID
    let choice: GuideAction
    let detail: ChannelDetail
}

private struct UpdatedLineupReview: View {
    let features: LiveFeatureData
    let directory: ChannelDirectory
    let review: LineupReview
    let start: () -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var rows: [ChannelRow]?
    @State private var failed = false

    var body: some View {
        NavigationStack {
            List {
                if let message = review.choice.confirmation {
                    Text(message).foregroundStyle(GuideInk.quiet)
                }
                if failed || review.visit != directory.visit {
                    Text("Couldn’t check this lineup. Return to the guide and refresh.")
                } else if let rows {
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, row in
                        ProgrammeLine(row: row, number: index + 1)
                    }
                } else {
                    ProgressView("Checking titles…")
                }
            }
            .navigationTitle("Updated lineup")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
            }
            .safeAreaInset(edge: .bottom) {
                if let rows, !rows.isEmpty, !failed, review.visit == directory.visit {
                    Button(action: start) {
                        Label(review.choice.label, systemImage: "play.fill")
                            .frame(maxWidth: .infinity, minHeight: 32)
                    }
                    .buttonStyle(.borderedProminent).tint(ShellPalette.accent).foregroundStyle(ShellPalette.canvas)
                    .padding().background(.regularMaterial)
                }
            }
            .task(id: review.id) {
                guard review.visit == directory.visit else { return }
                do {
                    let checked = try await features.updatedLineup(review.detail.programme, for: review.detail.card, from: directory)
                    guard !Task.isCancelled, features.session == directory.session else { return }
                    rows = checked
                } catch {
                    if !Task.isCancelled { failed = true }
                }
            }
        }
    }
}
