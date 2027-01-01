import SwiftUI

/// Actions have independent hit targets. A tap on a name never takes over a screen.
struct PlaybackDevices: View {
    let party: WatchParty
    @State private var offline = false
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.horizontalSizeClass) private var horizontalSize
    @Environment(\.verticalSizeClass) private var verticalSize
    private let badgeSize: CGFloat = 44
    private let labelSpacing: CGFloat = 12

    var body: some View {
        let screens = party.screens
        let groups = Dictionary(grouping: screens, by: \.section)
        if let replacement = party.replacement {
            Section {
                if let live = party.replacementScreen(replacement) {
                    PlaybackLabel(title: "Replace playback?", icon: "arrow.right.circle")
                        .font(.headline)
                    Text("This will stop what’s playing on \(live.name).")
                    Button("Cancel", role: .cancel, action: party.cancelReplacement)
                    Button(replacement.action, role: .destructive, action: party.confirmReplacement)
                        .accessibilityIdentifier("devices-confirm")
                } else {
                    PlaybackLabel(title: "Playback changed", icon: "exclamationmark.circle").font(.headline)
                    Text("Choose the device again.")
                    Button("Back to devices", action: party.cancelReplacement)
                }
            }
        } else {
            if let source = screens.first(where: { $0.device.key == $0.source }) {
                summary(source)
            }
            if let route = party.state.routing {
                let name = screens.first { $0.device.key == route.to }?.name ?? "device"
                switch route.action {
                case .add: progress("Adding \(name)…")
                case .remove: progress("Removing \(name)…")
                case .move: progress("Moving to \(name)…")
                }
            } else if let moving = party.moveDestination {
                progress("Moving to \(screens.first { $0.device.key == moving }?.name ?? "device")…")
            } else if party.state.reconnecting {
                progress("Reconnecting…")
            } else if party.checking {
                progress("Connecting to playback…")
            } else if screens.isEmpty {
                progress("Connecting to your devices…")
            }
            if let active = groups[0] {
                Section(active.first?.device.routing?.group != nil ? "Playing together" : "Current playback") {
                    ForEach(active) { row($0) }
                }
            }
            if let available = groups[1] {
                Section {
                    ForEach(available) { row($0) }
                } header: {
                    Text(groups[0] == nil ? "Your devices" : "Available devices")
                } footer: {
                    if let from = screens.first(where: { $0.device.key == $0.source && $0.device.routing?.group != nil }),
                       available.contains(where: { $0.actions.moveGroup != nil }) {
                        Text("Move switches playback from \(from.name). Other screens keep playing.")
                    } else if available.contains(where: { $0.actions.add != nil }) {
                        Text("Add to play together. Move to switch screens.")
                    }
                }
            }
            if let other = groups[2] {
                Section {
                    ForEach(other) { row($0) }
                } header: { Text("Other devices") } footer: {
                    if other.contains(where: { $0.device.key == party.you && $0.device.routing?.group != nil }) {
                        Text("Remove this device from its current group before adding it here.")
                    }
                }
            }
            if let hidden = groups[3] {
                Section {
                    DisclosureGroup("Offline (\(hidden.count))", isExpanded: $offline) {
                        ForEach(hidden) { row($0) }
                    }
                }
            }
            if screens.count == 1 {
                Text("Open Ferrex on another device with the same account.")
                    .font(.callout).foregroundStyle(.secondary)
            }
        }
    }

    private func progress(_ text: String) -> some View {
        HStack(spacing: 12) {
            ProgressView()
            Text(text).font(.callout)
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private func picker(_ screen: WatchParty.Screen) -> some View {
        let options = party.options
        if options.count > 1 {
            let current = options.first { $0.devices.contains(screen.device.key) }
            Menu {
                ForEach(options) { option in
                    Button {
                        party.choosePlayback(option)
                    } label: {
                        if option.id == current?.id { Label(option.label, systemImage: "checkmark") }
                        else { Text(option.label) }
                    }
                    .accessibilityIdentifier("playback-source-\(option.id)")
                }
            } label: {
                PlaybackLabel(title: current?.label ?? screen.name, icon: "chevron.down")
                    .foregroundStyle(ShellPalette.accent)
            }
            .accessibilityLabel("Switch playback")
            .accessibilityValue(current?.label ?? screen.name)
            .accessibilityIdentifier("remote-switch")
            .disabled(party.busy)
        }
    }

    @ViewBuilder private func remoteControls(_ screen: WatchParty.Screen) -> some View {
        if party.canDirect(screen) {
            let group = screen.device.routing?.group
            let session = screen.device.state.session
            let playing = group?.playing ?? (session?.rendering == .playing)
            let seekable = group == nil ? session?.durationUs != nil : group?.transport?.durationUs != nil
            PlaybackActions {
                if seekable {
                    Button { party.direct(screen, offset: -10) } label: {
                        PlaybackLabel(title: "10 s", icon: "gobackward.10")
                    }.accessibilityLabel("Back 10 seconds")
                }
                Button { party.direct(screen) } label: {
                    PlaybackLabel(title: playing ? "Pause" : "Play", icon: playing ? "pause.fill" : "play.fill")
                }.accessibilityIdentifier("remote-toggle")
                if seekable {
                    Button { party.direct(screen, offset: 30) } label: {
                        PlaybackLabel(title: "30 s", icon: "goforward.30")
                    }.accessibilityLabel("Forward 30 seconds")
                }
            }
            .disabled(party.busy)
        }
    }

    @ViewBuilder
    private func summary(_ screen: WatchParty.Screen) -> some View {
        let group = screen.device.routing?.group
        let session = screen.device.state.session
        let local = screen.device.key == party.you
        let room = group?.room == party.room?.room ? party.room : nil
        Section {
            VStack(alignment: .leading, spacing: 10) {
                picker(screen)
                let localTitle = local ? party.localTitle : nil
                let sourceTitle = localTitle ?? session?.channel?.title ?? "Now playing"
                Text(room?.media?.title ?? group?.title ?? sourceTitle)
                    .font(.title3.weight(.semibold))
                    .lineLimit(3)
                if let room {
                    PlaybackLabel(title: room.members.count == 1 ? "1 screen" : "\(room.members.count) screens",
                                  icon: "rectangle.on.rectangle")
                        .foregroundStyle(.secondary)
                    PlaybackActions {
                        if party.canControl {
                            Button(action: party.toggle) {
                                let playing = room.timeline.ratePpm > 0
                                PlaybackLabel(title: playing ? "Pause" : "Play", icon: playing ? "pause.fill" : "play.fill")
                            }
                        }
                        if party.state.browsing && room.media != nil {
                            Button(action: party.watch) { PlaybackLabel(title: "Watch here", icon: "play.rectangle") }
                        }
                        if party.hasQueue {
                            Button {
                                party.open()
                                party.panel = .queue
                            } label: { PlaybackLabel(title: "Queue", icon: "list.number") }
                        }
                    }
                    .disabled(party.busy)
                } else {
                    if party.options.count < 2 {
                        PlaybackLabel(title: screen.name, icon: screen.platform.symbol)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    remoteControls(screen)
                }
            }
            .padding(.vertical, 6)
            .listRowBackground(ShellPalette.bar)
        }
    }

    private func identity(_ screen: WatchParty.Screen) -> some View {
        let active = screen.actions.active
        let tint = active ? ShellPalette.accent : ShellPalette.text
        let here = screen.device.key == party.you
        let badge = PlaybackSymbol(name: screen.platform.symbol, size: 23)
            .frame(width: badgeSize, height: badgeSize)
            .foregroundStyle(tint)
            .background(tint.opacity(0.10), in: Circle())
            .overlay(alignment: .bottomTrailing) {
                if active {
                    PlaybackSymbol(name: "checkmark.circle.fill", size: 16)
                        .foregroundStyle(ShellPalette.accent)
                        .background(ShellPalette.canvas, in: Circle())
                }
            }
        let name = Text(screen.name)
            .font(.body.weight(.medium))
            .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
        // Keep each separator with its preceding word as a long status wraps.
        let status = Text(screen.details(here: here).joined(separator: "\u{202f}· "))
            .font(.subheadline)
            .foregroundStyle(active ? ShellPalette.accent : ShellPalette.muted)
            .lineLimit(typeSize.isAccessibilitySize ? nil : 3)
        return Group {
            if typeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: labelSpacing) {
                        badge
                        name
                    }
                    status
                }
            } else {
                HStack(spacing: labelSpacing) {
                    badge
                    VStack(alignment: .leading, spacing: 3) {
                        name
                        status
                    }
                }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityValue(active ? "Active" : "")
    }

    private func row(_ screen: WatchParty.Screen) -> some View {
        let inset = typeSize.isAccessibilitySize ? 0 : badgeSize + labelSpacing
        return Group {
            if hasActions(screen) {
                ViewThatFits(in: .horizontal) {
                    // Use the same columns down a portrait list, even when a
                    // short device name would fit beside just one button.
                    if horizontalSize == .regular || verticalSize == .compact {
                        HStack(spacing: 16) {
                            identity(screen)
                            PlaybackActions { actions(screen) }.fixedSize(horizontal: true, vertical: false)
                        }
                    }
                    VStack(alignment: .leading, spacing: 8) {
                        identity(screen)
                        PlaybackActions(indent: inset) { actions(screen) }
                    }
                }
                .disabled(party.busy)
            } else {
                identity(screen)
            }
        }
        .alignmentGuide(.listRowSeparatorLeading) { _ in inset }
        .listRowInsets(EdgeInsets(top: 12, leading: 16, bottom: 12, trailing: 16))
        .listRowBackground(screen.actions.active ? ShellPalette.accent.opacity(0.095) : ShellPalette.bar)
    }

    private func hasActions(_ screen: WatchParty.Screen) -> Bool {
        let controls = screen.actions
        return party.canSelect(screen) || controls.remove != nil || controls.add != nil
            || controls.moveGroup != nil || controls.transfer != nil
    }

    @ViewBuilder private func actions(_ screen: WatchParty.Screen) -> some View {
        let controls = screen.actions
        if party.canSelect(screen) {
            action("Select", "checkmark.circle", screen) { party.select(screen) }
        }
        if let remove = controls.remove {
            action("Remove", "minus.circle", screen) { party.routeDevice(screen, remove) }
        }
        if let add = controls.add {
            action(screen.device.key == party.you ? "Add here" : "Add", "plus.circle", screen) { party.routeDevice(screen, add) }
        }
        if let move = controls.moveGroup {
            action("Move", "arrow.right", screen) { party.routeDevice(screen, move) }
        } else if controls.transfer != nil {
            action("Move", "arrow.right", screen) { party.move(screen) }
        }
    }

    private func action(_ label: String, _ icon: String, _ screen: WatchParty.Screen,
                        perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            PlaybackLabel(title: label, icon: icon)
        }
        .accessibilityLabel("\(label), \(screen.name)")
        .accessibilityIdentifier("devices-\(label == "Add here" ? "add" : label.lowercased())-\(screen.id)")
    }
}

private extension WatchParty.Screen {
    var platform: (symbol: String, name: String) {
        switch device.platform {
        case "ios": ("iphone", "iPhone or iPad")
        case "android-phone": ("rectangle.portrait", "Android phone")
        case "android-tv", "tv": ("tv", "TV")
        case "tablet", "ipad": ("ipad", "Tablet")
        case "laptop": ("laptopcomputer", "Laptop")
        default: ("desktopcomputer", "Desktop")
        }
    }

    func details(here: Bool) -> [String] {
        let prefix = here ? "This device" : platform.name
        if device.presence == .offline { return [prefix, "Offline"] }
        if device.presence == .reconnecting { return [prefix, "Reconnecting…"] }
        if let group = device.routing?.group {
            if !actions.active, let title = group.title { return [prefix, title, group.health.label] }
            var details = [prefix]
            if device.key == source && group.screens > 1 { details.insert("Selected", at: 0) }
            if group.host { details.append("Host") }
            return details + [group.health.label]
        }
        if let session = device.state.session {
            let status: String = switch session.rendering {
            case .playing: "Playing"
            case .paused: "Paused"
            case .loading: "Opening…"
            case .buffering: "Buffering…"
            }
            return [prefix, status]
        }
        if actions.active { return [prefix, "Current playback"] }
        if !device.caps.video { return [prefix, device.caps.audio ? "Audio only" : "Video unavailable"] }
        if !device.state.acceptsRemoteStart && !here { return [prefix, "Join from this device"] }
        return [prefix, "Ready"]
    }
}
