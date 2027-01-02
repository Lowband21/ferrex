import SwiftUI
import FerrexDesign
import UIKit
import enum FerrexRemoteCoreFfi.PartyHealth
import enum FerrexRemoteCoreFfi.PartyProblem
import struct FerrexRemoteCoreFfi.PartySnapshot
import struct FerrexRemoteCoreFfi.PartyMember

extension View {
    func watchPartySheet(_ party: WatchParty?, player: Bool) -> some View {
        overlay(alignment: .top) {
            if let party, !party.showing, party.usesPlayerSheet == player, let pending = party.connectingMusic {
                Button { party.cancelMusicCheck(pending.id) } label: {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text(pending.label)
                        Text("Cancel").bold()
                    }
                    .padding()
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
                }.padding().accessibilityIdentifier("cancel-listening-check")
            }
        }
        .sheet(isPresented: Binding(get: { party?.showing == true && party?.usesPlayerSheet == player }, set: { value in
            if !value && party?.showing == true && party?.usesPlayerSheet == player { party?.dismiss() }
        }), onDismiss: { party?.didDismiss() }) {
            if let party { WatchPartySheet(party: party) }
        }
    }
}

/// Stay out of the picture during ordinary playback. A group hold explains
/// why a perfectly healthy local player has paused. A film that goes on while
/// the party looks for its server needs no word.
struct WatchPartyStatus: View {
    let party: WatchParty
    /// The film runs on this screen.
    let plays: Bool

    var body: some View {
        if let room = party.room, party.state.reconnecting ? !plays : room.waiting, party.restart.words == nil {
            VStack {
                Label(party.state.reconnecting ? "Reconnecting to watch party…" : "Waiting for buffering to finish…",
                      systemImage: "person.2")
                    .font(.callout.weight(.medium))
                    .padding(12)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
                    .padding(.top, 64)
                Spacer()
            }
            .allowsHitTesting(false)
        }
    }
}

private extension PartySnapshot {
    var hasSuccessor: Bool { members.contains { !$0.yours && $0.canHost } }
}

private struct WatchPartySheet: View {
    let party: WatchParty
    @State private var confirmation: Decision?
    @State private var copied: String?
    @State private var detent: PresentationDetent = .medium
    @FocusState private var editing: Bool

    private enum Decision {
        case join(String?)
        case host(PartySnapshot, PartyMember, Int)
        case end(String)

        var title: String {
            switch self {
            case .join: "Replace what’s playing here and join the party?"
            case .host(_, let member, let number):
                "Make \(member.name) the host on \(member.platform) \(number)?"
            case .end: "End the party and pause every screen?"
            }
        }
    }

    var body: some View {
        NavigationStack {
            FerrexList {
                if party.devicesOpen {
                    PlaybackDevices(party: party)
                } else if party.checking && (!party.state.reconnecting || party.room == nil) {
                    Section {
                        HStack(spacing: 12) {
                            ProgressView()
                            Text(party.resolving ? "Opening this copy…" : "Checking access to the title…")
                        }
                    }
                } else if let room = party.room {
                    if let decision = party.playlistDecision {
                        Section {
                            Text(decision.question).font(.headline)
                            Button("Cancel", action: party.cancelTrackChange)
                            Button("Play for everyone") { party.confirmTrackChange(decision.id) }
                                .disabled(!party.directsPlaylist || !party.canControl)
                        }
                    } else if let programme = room.programme, programme.live?.playlist != nil, party.panel == .results {
                        WatchPartyProgramme(party: party, room: room, programme: programme)
                            .disabled(party.state.reconnecting)
                    } else if let programme = room.programme, programme.live == nil {
                        if party.panel == .people || party.panel == .queue {
                            Section {
                                Picker("Watch party", selection: Binding(get: { party.panel == .queue },
                                                                       set: { party.panel = $0 ? .queue : .people })) {
                                    Text("People · \(room.members.count)").tag(false)
                                    Text("Queue · \(programme.queue.count)").tag(true)
                                }
                                .pickerStyle(.segmented)
                            }
                            controls(room)
                        }
                        if party.panel == .people {
                            people(room)
                        } else {
                            WatchPartyProgramme(party: party, room: room, programme: programme)
                                .disabled(party.state.reconnecting)
                        }
                    } else {
                        controls(room)
                        people(room)
                    }
                } else if party.state.available {
                    lobby
                } else if party.unsupported {
                    Text("This server doesn’t support watch parties yet.")
                } else {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("Connecting to your Ferrex server…")
                    }
                }
            }
            .listStyle(.insetGrouped)
            .scrollDismissesKeyboard(.interactively)
            .ferrexPageTitle(party.devicesOpen ? "Devices" : party.panelTitle)
            .toolbar {
                if !party.devicesOpen && !party.checking && (party.panel == .people || party.panel == .queue) {
                    ToolbarItem(placement: .topBarLeading) {
                        Button(action: party.openDevices) { Label("Devices", systemImage: PlaybackDevicesButton.symbol) }
                    }
                } else if !party.devicesOpen && party.panel != .people && party.panel != .queue && !party.checking {
                    ToolbarItem(placement: .topBarLeading) {
                        Button(action: party.back) { Label("Back", systemImage: "chevron.backward") }
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button(party.checking && !party.state.reconnecting && party.state.routing == nil ? "Cancel" : "Close", action: party.dismiss)
                }
            }
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if party.devicesOpen {
                    Button(action: party.open) {
                        footerLabel("Watch party", icon: "person.2")
                    }
                    .disabled(party.busy || party.replacement != nil)
                    .background(.bar)
                    .accessibilityIdentifier("watch-party-open")
                } else if let room = party.room, !party.resolving && party.panel == .people {
                    Button {
                        if room.code != nil && room.members.count > 1 && !room.hasSuccessor && !party.state.reconnecting {
                            confirmation = .end(room.room)
                        } else { party.leave() }
                    } label: {
                        footerLabel(room.programme?.live?.playlist != nil ? "Leave group" :
                                    (room.programme?.live == nil ? "Leave party" : "Leave channel playback"),
                                    icon: "rectangle.portrait.and.arrow.right")
                    }
                    .background(.bar)
                }
            }
            .ferrexFeedback((party.notice ?? party.state.problem?.label).map { detail in
                FerrexFeedback(party.panelTitle, detail, kind: party.playingHere || editing ? .warningToast : .alert)
            })
            .confirmationDialog(confirmation?.title ?? "", isPresented: Binding(
                get: { confirmation != nil }, set: { if !$0 { confirmation = nil } }),
                titleVisibility: .visible, presenting: confirmation) { decision in
                switch decision {
                case .join(let own): Button("Replace and join") { party.join(own: own) }
                case .host(let room, let member, _):
                    Button("Make host") { party.transfer(room.room, revision: room.revision, member: member.id) }
                case .end(let room): Button("End party", role: .destructive) { party.end(room) }
                }
                Button("Cancel", role: .cancel) {}
            }
        }
        .tint(ShellPalette.accent)
        .preferredColorScheme(.dark)
        .presentationDragIndicator(.visible)
        .presentationDetents([.medium, .large], selection: $detent)
        .onChange(of: party.devicesOpen, initial: true) { _, open in
            if open { detent = .large }
        }
        .onChange(of: party.panel, initial: true) { _, page in
            if page != .people { detent = .large }
        }
        .accessibilityIdentifier(party.devicesOpen ? "playback-devices" : "watch-party")
    }

    private func footerLabel(_ title: String, icon: String) -> some View {
        PlaybackLabel(title: title, icon: icon)
            .font(.body.weight(.medium))
            .lineLimit(1)
            .minimumScaleFactor(0.8)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 52)
            .contentShape(Rectangle())
    }

    @ViewBuilder private var lobby: some View {
        if party.canHost {
            Section {
                Button(action: party.start) { Label("Start a party here", systemImage: "person.2.badge.plus") }
                    .accessibilityIdentifier("party-start")
            } footer: {
                Text("Pauses this scene while people join. Everyone can control playback until you switch to host only.")
            }
        } else if party.state.continuous && !party.playingHere {
            Section {
                Button(action: party.start) { Label("Start a party", systemImage: "person.2.badge.plus") }
                    .accessibilityIdentifier("party-start")
            } footer: { Text("Invite people first, then pick a movie, episode or channel.") }
        }
        let legacy = party.state.rooms.filter { room in
            !party.devices.contains { $0.routing?.supported == true && $0.routing?.group?.room == room.room }
        }
        if !legacy.isEmpty {
            Section("Other watch parties") {
                ForEach(legacy, id: \.room) { room in
                    Button { join(room.room) } label: {
                        Label("Join \(room.device) · \(room.screens) watching", systemImage: "play.circle")
                    }
                }
            }
        }
        Section {
            TextField("Party code", text: Binding(get: { party.code }, set: { party.edit($0) }))
                .font(.title2.monospaced().weight(.medium))
                .textInputAutocapitalization(.characters)
                .keyboardType(.asciiCapable)
                .autocorrectionDisabled()
                .focused($editing)
                .submitLabel(.go)
                .onSubmit { join(nil) }
                .accessibilityIdentifier("party-code")
            Button(action: { join(nil) }) { Label("Join party", systemImage: "person.2") }
                .disabled(party.code.count != 6)
                .accessibilityIdentifier("party-join")
        } header: {
            Text("Join with a code")
        } footer: {
            Text("Enter the six characters from a host on this server.")
        }
        Section {
            Button(action: party.refresh) { Label("Refresh parties", systemImage: "arrow.clockwise") }
        } footer: {
            if !party.playingHere && !party.state.continuous { Text("Play a movie or episode here to host a party.") }
        }
    }

    private func join(_ own: String?) {
        editing = false
        if party.playingHere { confirmation = .join(own) }
        else { party.join(own: own) }
    }

    @ViewBuilder private func controls(_ room: PartySnapshot) -> some View {
        let playing = room.timeline.ratePpm > 0
        Section {
            VStack(alignment: .leading, spacing: 5) {
                if let channel = room.programme?.channel {
                    Label(channel, systemImage: room.programme?.live?.playlist == nil ? "tv" : "music.note.list").font(.subheadline).foregroundStyle(.secondary)
                }
                Text(room.media?.title ?? "Nothing playing").font(.headline)
                Text(status(room)).font(.subheadline).foregroundStyle(.secondary)
            }
            if party.state.browsing && room.media != nil && !party.state.reconnecting {
                Button(action: party.watch) { Label("Return to playback", systemImage: "play.rectangle") }
                    .accessibilityIdentifier("party-watch")
            }
            if let live = room.programme?.live, let playlist = live.playlist,
               let occurrence = room.programme?.occurrence {
                Text(playlist.personalQueue ? "My devices" : (playlist.individual ? "First listener controls playback" : "Shared controls"))
                Text(playlist.recordListens
                     ? (playlist.personalQueue ? "One listening history across my devices." : "Each account earns its own listens.")
                     : "Independent · no library history")
                    .font(.caption)
                Button("Group playlist", systemImage: "music.note.list") {
                    party.find(.playlist(channel: live.channel, occurrence: occurrence), offset: UInt32.max)
                }
            }
            if party.canControl {
                Button(action: party.toggle) {
                    Label(room.waiting ? "Play anyway" : playing ? "Pause for all" : "Play for all",
                          systemImage: playing ? "pause.fill" : "play.fill")
                }
                .accessibilityIdentifier("party-toggle")
                if let live = room.programme?.live, room.shared || party.directsPlaylist {
                    if live.previous { Button("Previous for all", systemImage: "back.end.fill") { party.channelStep(previous: true) } }
                    if live.next { Button("Next for all", systemImage: "forward.end.fill") { party.channelStep(previous: false) } }
                    if live.nextTurn { Button("Next turn for all", systemImage: "forward.fill") { party.nextTurn() } }
                }
            }
            if party.canStopForEveryone {
                Button(action: party.stopForEveryone) { Label("Stop for everyone", systemImage: "stop.fill") }
                    .accessibilityHint(room.programme?.live?.playlist != nil ? "Stops listening on every screen" :
                                        (room.programme?.live == nil ? "Keeps the party and its queue open" : "Closes this channel on every screen"))
                    .accessibilityIdentifier("party-stop")
            }
        }
    }

    private func status(_ room: PartySnapshot) -> String {
        if party.state.reconnecting {
            return party.restart.ongoing ? "The server is restarting…" : "Reconnecting to the party…"
        }
        if room.programme?.blocked == true { return "The next title couldn’t play on every screen. Check the queue or pick another." }
        if room.media == nil { return "Everyone stays in the party between titles." }
        if room.waiting { return "Waiting for buffering to finish. Playback will resume together." }
        return room.timeline.ratePpm > 0 ? "Playing together" : "Paused"
    }

    @ViewBuilder private func invitations(_ room: PartySnapshot) -> some View {
        if let code = room.code, !party.state.reconnecting {
            Section("Invite people on your server") {
                let invitation = Text("\(code.prefix(3)) \(code.suffix(3))")
                    .font(.title.monospaced().weight(.semibold))
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                    .accessibilityLabel(code.map(String.init).joined(separator: " "))
                    .privacySensitive()
                let copy = Button(copied == code ? "Copied" : "Copy code") {
                    UIPasteboard.general.setItems([["public.utf8-plain-text": code]],
                        options: [.localOnly: true, .expirationDate: Date().addingTimeInterval(300)])
                    copied = code
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 0) {
                        invitation
                        Spacer(minLength: 16)
                        copy
                    }
                    VStack(alignment: .leading, spacing: 8) {
                        invitation
                        copy
                    }
                }
            }
        }
        Section {
            if room.code != nil && !party.state.reconnecting {
                Button(room.shared ? "Switch to host only" : "Let everyone control playback", action: party.share)
            }
        } footer: {
            Text(room.shared ? "Everyone can play, pause and seek." : "Only the host can control playback.")
        }
    }

    @ViewBuilder private func people(_ room: PartySnapshot) -> some View {
        invitations(room)
        Section {
            ForEach(Array(room.members.enumerated()), id: \.element.id) { index, member in
                DisclosureGroup {
                    Text(member.health.detail)
                        .font(.subheadline).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if room.code != nil && member.canHost && !member.yours && member.health != .reconnecting && !party.state.reconnecting {
                        Button("Make host") { confirmation = .host(room, member, index + 1) }
                            .buttonStyle(.borderless)
                            .frame(minHeight: 44)
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(member.name + (member.yours ? " · You" : "") + (member.host ? " · Host" : ""))
                            .font(.body.weight(.medium))
                        Text("\(member.platform) \(index + 1) · \(member.health.label)")
                            .font(.subheadline).foregroundStyle(.secondary)
                    }
                    .accessibilityElement(children: .combine)
                }
            }
        } header: {
            Text("Screens · \(room.members.count) of 10")
        } footer: {
            Text(room.code == nil ? "Audio, subtitles and volume stay on this screen."
                : "Tap a screen for details or to change hosts. Audio, subtitles and volume stay on this screen.")
        }
        if !party.state.reconnecting {
            Section {
                if party.controlling {
                    HStack {
                        Button("Resync here", action: party.resync)
                        Spacer()
                        if let me = room.members.first(where: { $0.yours }) {
                            Text(me.health.label).font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                }
                if room.code != nil {
                    Button("End for everyone…", role: .destructive) { confirmation = .end(room.room) }
                }
            } footer: {
                if room.code != nil && room.members.count > 1 {
                    Text(room.hasSuccessor ? "If you leave, another screen will host."
                                            : "Leaving ends the party. No other screen can host.")
                }
            }
        }
    }
}

extension PartyHealth {
    var detail: String {
        switch self {
        case .browsing: "This screen stays in the party and will join the next title."
        case .loading: "This screen is opening its copy of the title."
        case .aligning: "The player is matching its position to the party clock."
        case .ready: "Recent playback positions match the party clock."
        case .bestEffort: "Playback may drift while this screen follows the party clock."
        case .buffering: "This screen is buffering. Other screens can keep watching."
        case .reconnecting: "This screen is reconnecting to the party."
        }
    }

    var label: String {
        switch self {
        case .browsing: "Browsing"
        case .ready: "In sync"
        case .aligning: "Syncing…"
        case .bestEffort: "Best effort"
        case .buffering: "Buffering…"
        case .loading: "Opening…"
        case .reconnecting: "Reconnecting…"
        }
    }
}

private extension PartyProblem {
    var label: String {
        switch self {
        case .unavailable: "Check the code, your watch party permissions and access to this title on the same server."
        case .busy: "Finish the current device transfer or leave your other party first."
        case .queueFull: "The queue is full. Remove an item before adding another."
        case .cannotShare: "Every screen needs access. Check the channel or try another title."
        case .noProgramme: "There’s nothing to play in this channel yet. Check again when more titles are available."
        case .full: "This party already has ten screens."
        case .tooManyAttempts: "Too many tries. Wait a minute and try again."
        case .hostOnly: "Only the host can change playback right now."
        case .changed: "Playback just changed. Try again."
        case .ended: "The watch party ended. You can continue on this screen."
        case .disconnected: "The server didn’t respond. Check your connection and try again."
        }
    }
}
