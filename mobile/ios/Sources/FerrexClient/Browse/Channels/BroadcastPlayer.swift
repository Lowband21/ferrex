import AVFoundation
import AVKit
import SwiftUI
import FerrexDesign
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
    @State private var signal: Broadcast.Signal?
    @State private var received = Date.now
    @State private var at: Int?
    @State private var capture: Broadcast.Command?
    @State private var booking = false
    @State private var confirming = false
    @State private var expected: Broadcast.OnAir.Listing?
    @State private var feedback: String?
    @State private var actionIssue: String?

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
                    } label: { Label(switching?.title ?? source.title, systemImage: "chevron.down").lineLimit(1).frame(minHeight: 44) }
                    .disabled(changing || booking || player == nil)
                    if changing { ProgressView().accessibilityLabel("Switching channel") }
                } else { Text(source.title).font(.headline).lineLimit(1) }
                Spacer()
                if player != nil, let air = signal?.air, !ended, !changing {
                    captureAction(air)
                }
            }.padding(.horizontal)
            if let player {
                BroadcastVideo(player: player).frame(maxWidth: .infinity, maxHeight: .infinity)
                    .ferrexFeedback(reports, toastEdge: .top)
            } else if let problem {
                Spacer()
                Text(problem).multilineTextAlignment(.center).padding()
                Button("Watch here") { visit = UUID() }.buttonStyle(.bordered).controlSize(.large)
                Spacer()
            } else { Spacer(); ProgressView("Tuning…"); Spacer() }
            if let player {
                let now = signal?.air.map { $0.now + max(0, Int(Date.now.timeIntervalSince(received))) }
                let reading = BroadcastReadout(air: changing ? nil : signal?.air, at: at, now: now, ended: ended)
                BroadcastControls(behind: behind, growing: ticket?.fromStart == true, ended: ended,
                                  rewind: { BroadcastPlayback.rewind(player) },
                                  beginning: { Task { _ = await BroadcastPlayback.beginning(player) } },
                                  jump: { BroadcastPlayback.jumpToLive(player) }, reading: reading)
                    .padding(.horizontal)
            }
        }
        .preferredColorScheme(.dark)
        .background(Color.black.ignoresSafeArea())
        .tint(GuideInk.accent)
        .task(id: visit) { await open(visit) }
        .task(id: ticket?.screen) { await observe() }
        .task(id: ticket?.screen) { await renew() }
        .task(id: feedback) {
            if feedback != nil {
                do { try await Task.sleep(for: .seconds(7)) } catch { return }
                feedback = nil
            }
        }
        .onChange(of: phase) { _, next in if next == .background { leave() } }
        .onDisappear { stop() }
    }

    private var reports: [FerrexFeedback] {
        var items: [FerrexFeedback] = []
        if let actionIssue {
            items.append(FerrexFeedback("Live TV", actionIssue, onDismiss: { self.actionIssue = nil }))
        }
        if let feedback { items.append(FerrexFeedback(feedback, kind: .toast)) }
        if let hint { items.append(FerrexFeedback("Live TV", hint, kind: .warningToast)) }
        return items
    }

    @ViewBuilder private func captureAction(_ air: Broadcast.OnAir) -> some View {
        if air.own_recording == true {
            Image(systemName: "record.circle.fill").foregroundStyle(.red).accessibilityLabel("Recording now")
        } else if service.session.fullAccess && air.can_record && air.own_recording == false {
            let live = air.now + max(0, Int(Date.now.timeIntervalSince(received)))
            let programme = confirming ? expected : air.playing(live)
            let title = programme?.label ?? air.station
            Button {
                let now = air.now + max(0, Int(Date.now.timeIntervalSince(received)))
                expected = air.playing(now)
                confirming = true
            } label: {
                Image(systemName: "record.circle").font(.title2).frame(width: 44, height: 44)
            }
            .disabled(booking || feedback != nil)
            .accessibilityLabel(capture != nil && capture?.expected_airing == programme ? "Retry recording" : "Record now")
            .confirmationDialog("Record \(title)?", isPresented: $confirming, titleVisibility: .visible) {
                Button("Start recording") { record() }
                Button("Cancel", role: .cancel) {}
            } message: {
                if let programme {
                    let end = broadcastEnd(start: programme.start, end: programme.end, inferred: programme.end_inferred)
                    Text("Recording starts live and runs until \(end). Earlier buffered video won’t be saved.")
                } else {
                    Text("Recording starts live and continues for one hour without a listing.")
                }
            }
        }
    }

    private func record() {
        guard let screen = ticket?.screen, let air = signal?.air, air.can_record, air.own_recording == false,
              !booking, air.channel == source.channel, !ended else { return }
        let live = air.now + max(0, Int(Date.now.timeIntervalSince(received)))
        actionIssue = nil
        guard air.playing(live) == expected else {
            actionIssue = "The listing changed. Choose Record now to review the new programme."
            return
        }
        let retry = capture.flatMap { $0.expected_airing == expected ? $0 : nil }
        let action = retry ?? Broadcast.Command(op: "schedule", channel: air.channel,
            request: UUID().uuidString.lowercased(), schedule: .init(kind: "now", seconds: expected == nil ? 3600 : nil),
            options: .init(), expected_airing: expected)
        capture = action
        booking = true
        Task {
            defer { if ticket?.screen == screen { booking = false } }
            do {
                let result = try await service.recordings(action)
                guard ticket?.screen == screen else { return }
                if result.receipt.review != nil { actionIssue = result.receipt.text }
                else { feedback = result.receipt.text }
                capture = nil
            } catch {
                guard ticket?.screen == screen else { return }
                if action.expected_airing != nil, case .http(409) = error as? NativeRequestError {
                    capture = nil
                    actionIssue = "The listing or schedule changed. Check the live programme and try again."
                } else { actionIssue = BroadcastBrowser.problem(error) }
            }
        }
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
        at = nil
        signal = nil
        capture = nil
        feedback = nil
        actionIssue = nil
        booking = false
        confirming = false
        expected = nil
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
        actionIssue = nil
        hint = nil
        defer {
            if attempt == visit { switching = nil; step = nil }
        }
        do {
            if let step {
                guard let guide, let index = guide.channels.firstIndex(where: { $0.id == source.channel }),
                      let next = filter.adjacent(index: index, delta: step, total: guide.total) else {
                    actionIssue = "The guide changed. Refresh and try again."
                    return
                }
                page = next.page
                if page != filter { lineup = try await service.guide(page) }
                guard visit == attempt && !Task.isCancelled else { return }
                guard let lineup, lineup.channels.indices.contains(next.index) else {
                    actionIssue = "The guide changed. Refresh and try again."
                    return
                }
                let row = lineup.channels[next.index]
                target = Broadcast.Tune(channel: row.id, title: row.label)
                switching = target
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
            if case .http(409) = error as? NativeRequestError {
                if player != nil { actionIssue = "The channel hasn’t changed. Close another stream or try again later." }
                else {
                    stop()
                    problem = target.unavailableMessage
                }
            } else if player != nil {
                actionIssue = BroadcastBrowser.problem(error)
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
                at = signal?.playhead(date: item.currentDate(), behind: behind,
                                      elapsed: Int(Date.now.timeIntervalSince(received)))
                if ticks > 30 && (pendingStart || item.status == .unknown) { throw NativeRequestError.closed }
                ticks += 1
                try await Task.sleep(for: .seconds(1))
            }
        } catch {
            guard !Task.isCancelled, ticket?.screen == granted.screen else { return }
            fail(error)
        }
    }

    // A slow heartbeat must not freeze the local playhead or prevent the
    // decoder from starting an in-progress recording from the beginning.
    private func renew() async {
        guard let granted = ticket, player != nil else { return }
        var missed = 0
        while !Task.isCancelled && ticket?.screen == granted.screen {
            do {
                let status = try await service.renew(granted, position: recordingPosition)
                guard !Task.isCancelled, ticket?.screen == granted.screen else { return }
                signal = status
                received = .now
                if status.air?.own_recording == true { capture = nil }
                if status.ended || status.air?.can_record != true || status.air?.own_recording != false { confirming = false }
                hint = status.problem
                ended = status.ended
                missed = 0
            } catch {
                guard !Task.isCancelled, ticket?.screen == granted.screen else { return }
                missed += 1
                if case let .http(code) = error as? NativeRequestError, code == 404 || code == 410 {
                    // Our own switch can replace the old ticket before its final renewal returns.
                    if changing {
                        do { try await Task.sleep(for: .milliseconds(500)) } catch { return }
                        continue
                    }
                    stop()
                    problem = "This viewing session ended. It may be open on another screen."
                    return
                }
                if case let .http(code) = error as? NativeRequestError, code == 401 || code == 403 {
                    fail(error)
                    return
                }
                if missed >= 3 || service.features.session != service.session {
                    fail(error)
                    return
                }
            }
            do { try await Task.sleep(for: .seconds(missed == 0 ? 12 : 3)) } catch { return }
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

/// At a delayed position the following show can already be on air.
struct BroadcastReadout {
    let time: String
    let title: String
    let following: String?

    init?(air: Broadcast.OnAir?, at: Int?, now: Int?, ended: Bool) {
        guard let air, let at else { return nil }
        time = broadcastTime(at)
        title = air.playing(at)?.label ?? "No listing at this time"
        following = air.following(at).map { listing in
            let start = broadcastTime(listing.start)
            let phase = !ended && listing == air.playing(now ?? air.now) ? "Live now" : "Next"
            return "\(phase)   \(start)   \(listing.label)"
        }
    }
}

struct BroadcastControls: View {
    let behind: Int
    let growing, ended: Bool
    let rewind, beginning, jump: () -> Void

    var reading: BroadcastReadout? = nil
    @Environment(\.verticalSizeClass) private var height

    var body: some View {
        if height == .compact {
            // Keep the video tall enough for AVKit's own transport and captions.
            HStack(spacing: 10) {
                back
                VStack(alignment: .leading, spacing: 2) {
                    if let reading {
                        Text(reading.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                    }
                    HStack(spacing: 8) {
                        if let reading {
                            Text(reading.time).monospacedDigit().foregroundStyle(GuideInk.accent)
                        }
                        clock.layoutPriority(1)
                    }.font(.caption)
                }.frame(maxWidth: .infinity, alignment: .leading)
                actions
            }
        } else {
            VStack(spacing: 10) {
                if let reading {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(alignment: .firstTextBaseline) {
                            Text(reading.time).monospacedDigit().foregroundStyle(GuideInk.accent)
                                .fixedSize(horizontal: true, vertical: false)
                            Text(reading.title).lineLimit(2).fontWeight(.semibold)
                                .fixedSize(horizontal: false, vertical: true)
                        }.font(.headline).accessibilityElement(children: .combine)
                        if let following = reading.following {
                            Text(following).lineLimit(2).font(.callout).foregroundStyle(GuideInk.quiet)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { back; clock; actions }
                        .fixedSize(horizontal: true, vertical: false)
                    VStack(spacing: 4) {
                        clock
                        HStack(spacing: 6) { back; actions }
                    }
                }.frame(maxWidth: .infinity)
            }
        }
    }

    private var back: some View {
        Button(action: rewind) { Image(systemName: "gobackward.30").frame(minWidth: 44, minHeight: 44) }
            .accessibilityLabel("Go back 30 seconds")
    }

    private var clock: some View {
        let status = ended ? (growing ? "Recording finished" : "Buffered video") :
            (behind > 6 ? "\(GuideInk.time(UInt64(behind) * 1000)) behind live" : (growing ? "Recording now" : "LIVE"))
        return Text(status).monospacedDigit().font(height == .compact ? .caption : .callout)
    }

    @ViewBuilder private var actions: some View {
        if growing {
            Button(action: beginning) { Image(systemName: "backward.end.fill").frame(minWidth: 44, minHeight: 44) }
                .accessibilityLabel("Beginning")
        }
        if !ended && behind > 6 {
            ViewThatFits(in: .horizontal) {
                Button("Jump to live", action: jump).buttonStyle(.bordered).controlSize(.large).fixedSize()
                Button(action: jump) { Image(systemName: "forward.end.fill").frame(minWidth: 44, minHeight: 44) }
                    .buttonStyle(.bordered).accessibilityLabel("Jump to live")
            }
        }
    }
}
