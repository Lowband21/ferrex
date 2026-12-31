import AVFoundation
import AVKit
import SwiftUI
import FerrexFoundation

/// AVKit owns audio, captions, scrubbing and pause. This surface never
/// enrolls as a receiver, starts picture in picture or persists a media URL.
private struct BroadcastVideo: UIViewControllerRepresentable {
    let player: AVPlayer
    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let view = AVPlayerViewController()
        view.allowsPictureInPicturePlayback = false
        view.canStartPictureInPictureAutomaticallyFromInline = false
        view.updatesNowPlayingInfoCenter = false
        view.player = player
        return view
    }
    func updateUIViewController(_ view: AVPlayerViewController, context: Context) {
        if view.player !== player { view.player = player }
    }
    static func dismantleUIViewController(_ view: AVPlayerViewController, coordinator: ()) {
        view.player = nil
    }
}

struct BroadcastPlayer: View {
    let service: BroadcastService
    let changed: (Broadcast.Filter, Broadcast.Guide) -> Void
    @State private var guide: Broadcast.Guide?
    @State private var filter: Broadcast.Filter
    @State private var step: Int?
    private var changing: Bool { step != nil || switching != nil }
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var source: Broadcast.Tune
    @State private var visit = UUID()
    @State private var switching: Broadcast.Tune?
    @State private var player: AVPlayer?
    @State private var problem: String?
    @State private var hint: String?
    @State private var ticket: Broadcast.Ticket?
    @State private var behind = 0
    @State private var ended = false
    @State private var playingRecording = false

    init(service: BroadcastService, initial: Broadcast.Tune, guide: Broadcast.Guide?,
         filter: Broadcast.Filter, changed: @escaping (Broadcast.Filter, Broadcast.Guide) -> Void) {
        self.service = service
        self.changed = changed
        _guide = State(initialValue: guide)
        _filter = State(initialValue: filter)
        _source = State(initialValue: initial)
    }

    var body: some View {
        VStack(spacing: 8) {
            HStack {
                Button { leave() } label: { Image(systemName: "xmark.circle.fill").font(.title2).frame(width: 44, height: 44) }
                    .accessibilityLabel("Close player")
                Spacer()
                if source.channel != nil {
                    Menu {
                        if let guide, guide.total > 1 {
                            Button("Next channel") { step = 1; visit = UUID() }
                            Button("Previous channel") { step = -1; visit = UUID() }
                            Divider()
                        }
                        ForEach(guide?.channels ?? []) { row in
                            Button(row.label) { switchTo(row) }
                        }
                    } label: { Label(source.title, systemImage: "chevron.down").lineLimit(1).frame(minHeight: 44) }
                    .disabled(changing || player == nil)
                    if changing { ProgressView().accessibilityLabel("Switching channel") }
                } else { Text(source.title).font(.headline).lineLimit(1) }
                Spacer()
            }.padding(.horizontal)
            if let player {
                BroadcastVideo(player: player).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let problem {
                Spacer()
                Text(problem).multilineTextAlignment(.center).padding()
                Button("Try again") { visit = UUID() }.buttonStyle(.bordered)
                Spacer()
            } else { Spacer(); ProgressView("Tuning…"); Spacer() }
            if let hint { Text(hint).font(.caption).foregroundStyle(.orange).padding(.horizontal) }
            if let player {
                BroadcastControls(behind: behind, growing: ticket?.fromStart == true, ended: ended,
                                  rewind: { BroadcastPlayback.rewind(player) },
                                  beginning: { Task { _ = await BroadcastPlayback.beginning(player) } },
                                  jump: { BroadcastPlayback.jumpToLive(player) })
                    .padding(.horizontal)
            }
        }
        .preferredColorScheme(.dark)
        .background(Color.black.ignoresSafeArea())
        .tint(GuideInk.accent)
        .task(id: visit) { await open(visit) }
        .task(id: ticket?.screen) { await observe() }
        .onChange(of: phase) { _, next in if next == .background { leave() } }
        .onDisappear { stop() }
    }

    private func switchTo(_ station: Broadcast.Station) {
        guard !changing, source.channel != station.id else { return }
        switching = Broadcast.Tune(channel: station.id, title: station.label)
        visit = UUID()
    }

    private func leave() {
        stop()
        dismiss()
    }

    private var recordingPosition: Int? {
        guard playingRecording, let player else { return nil }
        return BroadcastPlayback.recordingPosition(player)
    }

    private func stop() {
        let position = recordingPosition
        playingRecording = false
        if let player {
            player.pause()
            service.features.data?.writeOwner?.stopBroadcast(player)
            player.replaceCurrentItem(with: nil)
            self.player = nil
        }
        if let ticket {
            self.ticket = nil
            Task { await service.release(ticket, position: position) }
        }
    }

    private func open(_ attempt: UUID) async {
        var target = switching ?? source
        var page = filter
        var lineup = guide
        problem = nil
        hint = nil
        defer {
            if attempt == visit { switching = nil; step = nil }
        }
        do {
            if let step {
                guard let guide, let index = guide.channels.firstIndex(where: { $0.id == source.channel }),
                      let next = filter.adjacent(index: index, delta: step, total: guide.total) else {
                    hint = "The guide changed. Refresh and try again."
                    return
                }
                page = next.page
                if page != filter { lineup = try await service.guide(page) }
                guard visit == attempt && !Task.isCancelled else { return }
                guard let lineup, lineup.channels.indices.contains(next.index) else {
                    hint = "The guide changed. Refresh and try again."
                    return
                }
                let row = lineup.channels[next.index]
                target = Broadcast.Tune(channel: row.id, title: row.label)
            }
            let granted = try await service.tune(target)
            guard visit == attempt && !Task.isCancelled else {
                Task { await service.release(granted) }
                return
            }
            // A rejected change leaves the old player and its renewal task
            // alone. A successful tune replaces that screen on the server.
            stop()
            if let lineup, target.channel != source.channel {
                filter = page
                guide = lineup
                changed(page, lineup)
            }
            source = target
            ticket = granted
            behind = 0
            ended = false
            guard let owner = try service.features.current(service.session).writeOwner else {
                throw NativeRequestError.stale
            }
            player = try owner.openBroadcast(screen: granted.screen, key: granted.key)
        } catch {
            guard visit == attempt && !Task.isCancelled else { return }
            if player != nil {
                hint = BroadcastBrowser.problem(error)
            } else {
                fail(error)
            }
        }
    }

    private func observe() async {
        guard let granted = ticket, let current = player else { return }
        do {
            var pendingStart = granted.fromStart
            var ticks = 0
            var missed = 0
            if !pendingStart { current.play() }
            while !Task.isCancelled && ticket?.screen == granted.screen {
                try Task.checkCancellation()
                guard let item = current.currentItem, item.status != .failed else { throw NativeRequestError.closed }
                if let offset = BroadcastPlayback.secondsBehindLive(current) {
                    if pendingStart && item.status == .readyToPlay {
                        pendingStart = false
                        let positioned = await BroadcastPlayback.beginning(current)
                        guard !Task.isCancelled, ticket?.screen == granted.screen else { return }
                        guard positioned else { throw NativeRequestError.closed }
                        playingRecording = true
                        current.play()
                    }
                    behind = offset
                }
                if ticks % 12 == 2 {
                    do {
                        let signal = try await service.renew(granted, position: recordingPosition)
                        guard ticket?.screen == granted.screen else { return }
                        hint = signal.problem
                        ended = signal.ended
                        missed = 0
                    } catch {
                        missed += 1
                        if missed >= 3 || service.features.session != service.session { throw error }
                        hint = "Waiting for the server…"
                    }
                }
                if ticks > 30 && (pendingStart || item.status == .unknown) { throw NativeRequestError.closed }
                ticks += 1
                try await Task.sleep(for: .seconds(1))
            }
        } catch {
            guard !Task.isCancelled, ticket?.screen == granted.screen else { return }
            fail(error)
        }
    }

    private func fail(_ error: Error) {
        stop()
        if case .closed = error as? NativeRequestError {
            problem = "The signal was interrupted or this format isn’t supported on iPhone."
        } else {
            problem = BroadcastBrowser.problem(error)
        }
    }
}

struct BroadcastControls: View {
    let behind: Int
    let growing, ended: Bool
    let rewind, beginning, jump: () -> Void

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { back; clock; actions }
                .fixedSize(horizontal: true, vertical: false)
            VStack(spacing: 4) {
                clock
                HStack(spacing: 6) { back; actions }
            }
        }.frame(maxWidth: .infinity)
    }

    private var back: some View {
        Button(action: rewind) { Image(systemName: "gobackward.30").frame(minWidth: 44, minHeight: 44) }
            .accessibilityLabel("Go back 30 seconds")
    }

    private var clock: some View {
        let status = ended ? (growing ? "Recording finished" : "Buffered video") :
            (behind > 12 ? "\(GuideInk.time(UInt64(behind) * 1000)) behind live" : "LIVE")
        return Text(status).monospacedDigit().font(.callout)
    }

    @ViewBuilder private var actions: some View {
        if growing {
            Button(action: beginning) { Image(systemName: "backward.end.fill").frame(minWidth: 44, minHeight: 44) }
                .accessibilityLabel("Beginning")
        }
        if !ended {
            ViewThatFits(in: .horizontal) {
                Button("Jump to live", action: jump).buttonStyle(.bordered).fixedSize()
                Button(action: jump) { Image(systemName: "forward.end.fill").frame(minWidth: 44, minHeight: 44) }
                    .buttonStyle(.bordered).accessibilityLabel("Jump to live")
            }
        }
    }
}
