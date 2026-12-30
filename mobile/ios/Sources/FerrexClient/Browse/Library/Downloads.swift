import FerrexConnectFfi
import FerrexDesign
import FerrexFoundation
import SwiftUI

struct DownloadsButton: View {
    let device: DeviceDownloads
    var body: some View {
        Button("Downloads" + (device.percent.map { " · \($0)%" } ?? ""), systemImage: "arrow.down.circle") {
            device.presenting = true
            device.showPage(device.page)
        }.padding(.vertical, 6)
    }
}

struct DownloadsHost: ViewModifier {
    let model: SessionModel
    @Bindable var device: DeviceDownloads
    let covered: Bool
    func body(content: Content) -> some View {
        content
            .task(id: model.state) { await device.follow(model.state, model.writeOwner) }
            .safeAreaInset(edge: .bottom) {
                if let player = device.player, let selected = device.selected, player.listening && selected.current {
                    HStack {
                        Button(selected.item.title.title) { device.expanded = true; device.presenting = true }
                            .lineLimit(1)
                        Spacer()
                        Button(player.playing ? "Pause" : "Play") {
                            if player.playing { player.pause() } else { player.play() }
                        }
                        Button("Stop") { device.finish() }
                    }.padding(.horizontal).padding(.vertical, 8).background(.regularMaterial)
                } else if covered && device.visible {
                    DownloadsButton(device: device)
                }
            }
            .fullScreenCover(isPresented: $device.presenting) {
                DownloadsPage(device: device)
            }
    }
}

private struct DownloadsPage: View {
    let device: DeviceDownloads
    @Environment(\.scenePhase) private var phase
    var body: some View {
        if device.expanded, let player = device.player, let source = device.selected {
            VStack(spacing: 4) {
                if player.listening && (device.canNext || device.canPrevious) {
                    HStack {
                        Button("Previous") { device.change(true) }.disabled(!device.canPrevious)
                        Spacer()
                        Button("Next") { device.change(false) }.disabled(!device.canNext)
                    }.padding(.horizontal)
                }
                CatalogPlayerScreen(player: player, title: source.item.title.title, phase: phase,
                    notes: source.item.media, privateFolder: false,
                    minimize: { device.expanded = false; device.presenting = false },
                    back: { if player === device.player { device.closePlayer() } },
                    revoke: { if player === device.player { device.closePlayer() } })
                    .id(ObjectIdentifier(player))
            }
            .interactiveDismissDisabled()
        } else {
            NavigationStack {
                FerrexList {
                    Text("Signing out removes these copies.").font(.footnote)
                    if !device.limitsGib.isEmpty {
                        Menu {
                            ForEach(device.limitsGib, id: \.self) { gib in
                                Button("\(gib) GiB") { device.changeLimit(gib) }
                            }
                        } label: {
                            Label("Download limit \(device.limitGib) GiB · \(device.reservedMib) MiB reserved", systemImage: "internaldrive")
                        }
                        .disabled(device.transferring || device.player != nil)
                    }
                    if let notice = device.notice { Text(notice) }
                    if let percent = device.percent {
                        ProgressView(value: Double(percent), total: 100)
                        Button("Pause download") { device.cancel() }
                    }
                    if let list = device.lists.first(where: { $0.id == device.list }) {
                        Text(list.name).font(.title2)
                        if !list.recordListens { Text("Independent · Listening stays on this device.").font(.caption) }
                        Button("All downloads") { device.showList(nil) }
                        Button("Remove list only", role: .destructive) { device.removeList(list.id) }
                            .disabled(device.transferring || device.player != nil)
                    } else {
                        ForEach(device.lists, id: \.id) { list in
                            Button("\(list.name) · \(list.count) items") { device.showList(list.id) }
                        }
                    }
                    TimelineView(.periodic(from: .now, by: 10)) { context in
                        ForEach(Array(device.rows.enumerated()), id: \.offset) { index, entry in
                            row(entry, context.date, index)
                        }
                    }
                    HStack {
                        Button("Previous") { device.showPage(device.page - 1) }.disabled(device.page == 0)
                        Spacer()
                        Button("More") { device.showPage(device.page + 1) }.disabled(!device.more)
                    }.buttonStyle(.borderless)
                }
                .navigationTitle("Downloads")
                .toolbar { Button("Done") { device.presenting = false } }
            }
        }
    }

    private func row(_ entry: CatalogDownloadEntry, _ now: Date, _ index: Int) -> some View {
        let expiry = Date(timeIntervalSince1970: Double(entry.expiresMs) / 1000)
        let complete = entry.received == entry.byteLen
        return VStack(alignment: .leading, spacing: 6) {
            Text(entry.title.title).font(.headline)
            if let artist = entry.artist { Text(artist).font(.subheadline) }
            if let album = entry.album { Text(album).font(.caption) }
            if entry.localPositionOnly {
                Text("Position saved on this device only. Renew to resume syncing.").font(.caption)
            }
            if complete {
                Text(expiry > now ? "Until " + expiry.formatted(date: .abbreviated, time: .shortened) : "Expired")
                    .font(.caption)
            } else {
                ProgressView(value: Double(entry.received), total: Double(entry.byteLen))
            }
            HStack {
                Button(entry.resumeMs == nil ? "Play" : "Resume") { device.play(entry, index: index) }
                    .disabled(!complete || expiry <= now || device.switching)
                Spacer()
                Button(complete ? "Renew" : "Continue") { device.renew(entry) }
                    .disabled(!device.online || device.transferring || device.player != nil)
                Button("Remove", role: .destructive) { device.remove(entry) }
                    .disabled(device.transferring || device.player != nil)
            }.buttonStyle(.borderless)
            Divider()
        }.padding(.vertical, 4)
    }
}
