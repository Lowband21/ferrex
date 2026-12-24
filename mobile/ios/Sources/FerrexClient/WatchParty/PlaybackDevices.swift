import SwiftUI
import struct FerrexRemoteCoreFfi.Device

/// Actions have independent hit targets. A tap on a name never takes over a screen.
struct PlaybackDevices: View {
    let party: WatchParty
    @State private var offline = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let screens = party.screens
        let groups = Dictionary(grouping: screens, by: \.section)
        if let replacement = party.replacement {
            Section {
                if let live = party.replacementScreen(replacement) {
                    Label("Replace playback?", systemImage: "arrow.right.circle")
                        .font(.headline)
                    Text("This will stop what’s playing on \(live.name).")
                    Button("Cancel", role: .cancel, action: party.cancelReplacement)
                    Button(replacement.action, role: .destructive, action: party.confirmReplacement)
                        .accessibilityIdentifier("devices-confirm")
                } else {
                    Label("Playback changed", systemImage: "exclamationmark.circle").font(.headline)
                    Text("Choose the device again.")
                    Button("Back to devices", action: party.cancelReplacement)
                }
            }
        } else {
            if let source = screens.first(where: { $0.device.key == $0.source }),
               party.room != nil || source.device.routing?.group != nil || party.localTitle != nil || source.device.state.session?.channel != nil {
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
                Section(active.first?.device.routing?.group != nil ? "Watching together" : "Current playback") {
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
                        Text("Add to watch together. Move to switch screens.")
                    }
                }
            }
            if let other = groups[2] {
                Section("Other devices") {
                    ForEach(other) { row($0) }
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

    @ViewBuilder
    private func summary(_ screen: WatchParty.Screen) -> some View {
        let group = screen.device.routing?.group
        let session = screen.device.state.session
        Section {
            VStack(alignment: .leading, spacing: 10) {
                let sourceTitle = party.localTitle ?? session?.channel?.title ?? "Choose a title"
                Text(party.room?.media?.title ?? group?.title ?? sourceTitle)
                    .font(.title3.weight(.semibold))
                    .lineLimit(3)
                if let room = party.room {
                    Label(room.members.count == 1 ? "1 screen" : "\(room.members.count) screens", systemImage: "rectangle.on.rectangle")
                        .foregroundStyle(.secondary)
                    let layout = typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12))
                        : AnyLayout(HStackLayout(spacing: 16))
                    layout {
                        if party.canControl {
                            Button(action: party.toggle) {
                                if room.timeline.ratePpm > 0 { Label("Pause", systemImage: "pause.fill") }
                                else { Label("Play", systemImage: "play.fill") }
                            }
                        }
                        if party.state.browsing && room.media != nil {
                            Button(action: party.watch) { Label("Watch here", systemImage: "play.rectangle") }
                        }
                        if room.programme != nil {
                            Button {
                                party.open()
                                party.panel = .queue
                            } label: { Label("Queue", systemImage: "list.number") }
                        }
                    }
                    .buttonStyle(.borderless)
                    .disabled(party.busy)
                } else {
                    Label(screen.name, systemImage: screen.symbol)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 6)
        }
    }

    private func row(_ screen: WatchParty.Screen) -> some View {
        let tint = screen.actions.active ? ShellPalette.accent : ShellPalette.text
        let here = screen.device.key == party.you
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 13) {
                Image(systemName: screen.symbol)
                    .imageScale(.large)
                    .frame(width: 44, height: 44)
                    .foregroundStyle(tint)
                    .background(tint.opacity(0.10), in: Circle())
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    Text(screen.name).font(.body.weight(.medium)).lineLimit(2)
                    Text(screen.detail(here: here))
                        .font(.subheadline)
                        .foregroundStyle(screen.actions.active ? ShellPalette.accent : ShellPalette.muted)
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 3)
                }
                Spacer(minLength: 0)
                if screen.actions.active {
                    Image(systemName: "checkmark.circle.fill").foregroundStyle(ShellPalette.accent)
                        .accessibilityLabel("Active")
                }
            }
            .accessibilityElement(children: .combine)
            if hasActions(screen) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { actions(screen) }.fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: 6) { actions(screen) }
                }
                .buttonStyle(.bordered)
                .disabled(party.busy)
            }
        }
        .padding(.vertical, 3)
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
            action("Add", "plus.circle", screen) { party.routeDevice(screen, add) }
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
            Label(label, systemImage: icon).font(.callout.weight(.medium)).frame(minHeight: 36)
        }
        .accessibilityLabel("\(label), \(screen.name)")
        .accessibilityIdentifier("devices-\(label.lowercased())-\(screen.id)")
    }
}

private extension WatchParty.Screen {
    var symbol: String {
        switch device.platform {
        case "ios": "iphone"
        case "android-phone": "rectangle.portrait"
        case "android-tv", "tv": "tv"
        case "tablet": "ipad"
        case "laptop": "laptopcomputer"
        default: "desktopcomputer"
        }
    }

    func detail(here: Bool) -> String {
        let type: String = switch device.platform {
        case "ios": "iPhone or iPad"
        case "android-phone": "Android phone"
        case "android-tv", "tv": "TV"
        case "tablet": "Tablet"
        case "laptop": "Laptop"
        default: "Desktop"
        }
        let prefix = here ? "This device" : type
        if device.presence == .offline { return "\(prefix) · Offline" }
        if device.presence == .reconnecting { return "\(prefix) · Reconnecting…" }
        if let group = device.routing?.group {
            let selected = device.key == source && group.screens > 1 ? "Selected · " : ""
            let role = group.host ? "Host · " : ""
            if !actions.active, let title = group.title { return "\(prefix) · \(title) · \(group.health.label)" }
            return "\(selected)\(prefix) · \(role)\(group.health.label)"
        }
        if let session = device.state.session {
            if session.controlOnly { return "\(prefix) · Catalog playback" }
            let status: String = switch session.rendering {
            case .playing: "Playing"
            case .paused: "Paused"
            case .loading: "Opening…"
            case .buffering: "Buffering…"
            }
            return "\(prefix) · \(status)"
        }
        if actions.active { return "\(prefix) · Current playback" }
        if !device.caps.video { return device.caps.audio ? "\(prefix) · Audio only" : "\(prefix) · Video unavailable" }
        if !device.state.acceptsRemoteStart && !here { return "\(prefix) · Join from this device" }
        return "\(prefix) · Ready"
    }
}

