import SwiftUI
import FerrexConnectFfi
import FerrexFoundation

/// An inspection sheet, never a list of launchable episodes. Close it or
/// change the programme using the receipt bound to the visible player.
struct PlayerChannelLineup: View {
    let controller: PlayerController
    let session: ChannelPlayerSession
    let generation: Int
    @Environment(\.dismiss) private var dismiss
    @State private var order: PlayerChannelOrder?
    @State private var now = ContinuousClock.now
    @State private var failed = false
    @State private var endingLineup: Int?
    @State private var attempt = 0

    var body: some View {
        PageScrollView {
            LazyVStack(alignment: .leading, spacing: 18) {
                Text(session.title).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                if let order {
                    current(order)
                    controls
                    section("Up next", entries: order.upcoming, start: order.cursor + 2)
                    if order.hasPreview {
                        if order.preview(at: now).isEmpty {
                            Text("The preview has expired. Check Channels for updated turns.")
                                .font(.callout).foregroundStyle(GuideInk.quiet)
                        } else {
                            section("Preview · Later turns", entries: order.forecast, start: 1)
                            Text(order.hasMore ? "More titles may follow. This order can change." : "What you watch can change this order.")
                                .font(.caption).foregroundStyle(GuideInk.quiet)
                        }
                    }
                    section("Earlier", entries: order.earlier, start: 1)
                } else if failed {
                    Text("The lineup couldn’t be shown. Playback can continue.")
                    Button("Try again") { attempt &+= 1 }.frame(minHeight: 44)
                } else {
                    ProgressView("Checking lineup…")
                }
            }
            .padding(20)
            .frame(maxWidth: 720, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(ShellPalette.canvas)
        .foregroundStyle(ShellPalette.text)
        .tint(GuideInk.accent)
        .confirmLineupEnd($endingLineup, controller: controller) { dismiss() }
        .task(id: attempt) {
            failed = false
            do {
                let result = try await session.playerOrder()
                guard !Task.isCancelled, generation == controller.playbackGeneration, controller.channel === session else { return }
                now = .now
                order = result
                guard let deadline = result.deadline, now < deadline else { return }
                try await Task.sleep(until: deadline, clock: .continuous)
                now = .now
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }

    private func current(_ order: PlayerChannelOrder) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            let status = controller.status == .paused ? "Paused" : "Now playing"
            let count = "\(order.cursor + 1) of \(order.entries.count)"
            let place = order.replaying ? "Replay" : session.view?.session.kind == .personal ? "This turn · \(count)" : count
            Text("\(status)  ·  \(place)")
                .font(.subheadline.weight(.medium)).foregroundStyle(GuideInk.accent)
            if order.current.route != nil {
                Text(controller.title).font(.title3.bold())
                if let position = controller.position, let duration = position.duration,
                   duration.isFinite, position.seconds.isFinite, duration > 0 {
                    ProgressView(value: min(max(position.seconds, 0), duration), total: duration)
                        .tint(GuideInk.progress)
                        .accessibilityLabel("Playback progress")
                }
            } else {
                Text("Unavailable programme")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14).background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
    }

    @ViewBuilder
    private var controls: some View {
        let previous = session.view?.canPrevious == true
        let next = session.view?.canNext == true
        if previous || next {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { neighbors(previous, next) }.fixedSize()
                VStack(alignment: .leading) { neighbors(previous, next) }
            }
        }
        if session.view?.canSkipTurn == true {
            VStack(alignment: .leading, spacing: 4) {
                action(session.advanceLabel, symbol: "forward.fill", command: .skipTurn)
                if session.view?.session.kind == .personal {
                    Text("Save the rest of this turn for later.").font(.caption).foregroundStyle(GuideInk.quiet)
                }
            }
        }
    }

    @ViewBuilder private func neighbors(_ previous: Bool, _ next: Bool) -> some View {
        if previous { action("Previous title", symbol: "backward.end.fill", command: .previous) }
        if next { action("Next title", symbol: "forward.end.fill", command: .next) }
    }

    private func action(_ title: String, symbol: String, command: ChannelControl) -> some View {
        Button(title, systemImage: symbol) {
            guard generation == controller.playbackGeneration, controller.channel === session, session.allows(command) else { return }
            if command == .skipTurn && session.endsLineup {
                endingLineup = generation
                return
            }
            controller.changeProgramme(command, generation: generation)
            dismiss()
        }
        .disabled(!session.allows(command))
        .buttonStyle(.bordered)
        .controlSize(.large)
    }

    @ViewBuilder private func section(_ heading: String, entries: [ChannelRow], start: Int) -> some View {
        if !entries.isEmpty {
            Text(heading).font(.headline).foregroundStyle(GuideInk.accent).accessibilityAddTraits(.isHeader)
            ForEach(Array(entries.enumerated()), id: \.element.id) { index, row in
                ProgrammeLine(row: row, number: start + index)
                Divider().overlay(ShellPalette.line)
            }
        }
    }
}

extension View {
    @MainActor
    func confirmLineupEnd(_ request: Binding<Int?>, controller: PlayerController,
                          after: @escaping @MainActor () -> Void = {}) -> some View {
        confirmationDialog("Skip the last title?", isPresented: Binding(
            get: { request.wrappedValue != nil },
            set: { if !$0 { request.wrappedValue = nil } }
        ), titleVisibility: .visible, presenting: request.wrappedValue) { generation in
            Button("Skip last title", role: .destructive) {
                guard generation == controller.playbackGeneration, let channel = controller.channel,
                      channel.endsLineup, channel.allows(.skipTurn) else { return }
                controller.changeProgramme(.skipTurn, generation: generation)
                after()
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Skipping ends this lineup without marking the title as watched.")
        }
    }
}
