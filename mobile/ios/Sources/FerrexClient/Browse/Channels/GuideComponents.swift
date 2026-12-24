import SwiftUI
import FerrexConnectFfi

/// The same visual cues appear in the directory, programme, and editor.
enum GuideInk {
    static let accent = Color(red: 0.52, green: 0.79, blue: 0.79)
    static let raised = Color(red: 0.08, green: 0.14, blue: 0.17)
    static let quiet = Color(red: 0.70, green: 0.76, blue: 0.77)

    static func time(_ ms: UInt64) -> String {
        let seconds = ms / 1_000
        if seconds < 3_600 { return String(format: "%llu:%02llu", seconds / 60, seconds % 60) }
        return String(format: "%llu:%02llu:%02llu", seconds / 3_600, seconds / 60 % 60, seconds % 60)
    }
}

/// Keep disabled labels readable over both the guide and sheet material.
/// The system still owns focus, activation and disabled semantics.
struct ChannelPrimaryAction: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .foregroundStyle(enabled ? ShellPalette.canvas : GuideInk.quiet)
            .multilineTextAlignment(.center)
            .padding(.horizontal, 18).padding(.vertical, 8)
            .frame(minHeight: 48)
            .background(enabled ? GuideInk.accent : GuideInk.raised, in: Capsule())
            .contentShape(Capsule())
            .opacity(configuration.isPressed && enabled ? 0.78 : 1)
    }
}

/// Keep the primary action within reach on tall screens. In landscape,
/// with the keyboard up, or at large text sizes, leave enough room for
/// the form by moving the same action into its scrolling content.
struct ChannelActionLayout<Actions: View, Page: View>: View {
    @ScaledMetric(relativeTo: .footnote) private var minimumHeight: CGFloat = 280
    private let actions: Actions
    private let page: (Actions?) -> Page

    init(actions: Actions, @ViewBuilder page: @escaping (Actions?) -> Page) {
        self.actions = actions
        self.page = page
    }

    var body: some View {
        GeometryReader { space in
            let inline = space.size.height < max(300, minimumHeight)
            page(inline ? actions : nil)
                .safeAreaInset(edge: .bottom) {
                    if !inline { actions }
                }
        }
    }
}

/// Segmented controls keep their small labels at accessibility sizes.
/// Inside a Form or List the inline picker gives each choice its own row.
struct ChannelChoiceStyle: ViewModifier {
    @Environment(\.dynamicTypeSize) private var type

    func body(content: Content) -> some View {
        if type.isAccessibilitySize {
            content.pickerStyle(.inline)
        } else {
            content.pickerStyle(.segmented)
        }
    }
}

/// Give the current filter and every alternative a visible tap target even
/// when the four labels no longer fit in a single row.
struct ChannelFilterLayout: Layout {
    private func frames(width: CGFloat, subviews: Subviews) -> [CGRect] {
        var x: CGFloat = 0
        var y: CGFloat = 0
        var bottom: CGFloat = 0
        return subviews.map { view in
            let ideal = view.sizeThatFits(.unspecified)
            let size = ideal.width <= width ? ideal : view.sizeThatFits(.init(width: width, height: nil))
            if x > 0 && x + size.width > width {
                x = 0
                y = bottom + 8
            }
            let frame = CGRect(origin: CGPoint(x: x, y: y), size: size)
            x = frame.maxX + 8
            bottom = max(bottom, frame.maxY)
            return frame
        }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = frames(width: proposal.width ?? .infinity, subviews: subviews)
        return CGSize(width: rows.map(\.maxX).max() ?? 0, height: rows.map(\.maxY).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, frame) in zip(subviews, frames(width: bounds.width, subviews: subviews)) {
            view.place(at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                       anchor: .topLeading, proposal: ProposedViewSize(frame.size))
        }
    }
}

/// A local mark for channels with no image. Never request a poster using
/// an occurrence ID, which isn't a library identity.
struct ChannelMark: View {
    let title: String
    var ratio: CGFloat = 1.5

    private var ink: Color {
        switch title.utf16.reduce(0, { $0 &* 31 &+ Int($1) }) & 3 {
        case 0: Color(red: 0.32, green: 0.81, blue: 0.75)
        case 1: Color(red: 0.56, green: 0.69, blue: 0.89)
        case 2: Color(red: 0.64, green: 0.61, blue: 0.87)
        default: Color(red: 0.69, green: 0.8, blue: 0.53)
        }
    }

    var body: some View {
        Canvas { context, size in
            let short = min(size.width, size.height)
            for index in 0..<6 {
                let radius = short * (0.19 + 0.14 * CGFloat(index))
                let ring = CGRect(x: size.width * 1.04 - radius, y: size.height * 0.8 - radius,
                                  width: radius * 2, height: radius * 2)
                context.stroke(Path(ellipseIn: ring), with: .color(ink.opacity(0.78 - 0.12 * Double(index))),
                               lineWidth: short * 0.052)
            }
        }
        .background(LinearGradient(colors: [GuideInk.raised, ink.opacity(0.38)], startPoint: .topLeading, endPoint: .bottomTrailing))
        .overlay(alignment: .leading) {
            Text(title.split(whereSeparator: { $0.isWhitespace }).prefix(2).map { String($0.prefix(1)) }.joined().uppercased())
                .font(.system(size: 22, weight: .bold, design: .rounded)).lineLimit(1).minimumScaleFactor(0.7)
                .foregroundStyle(.white).padding(.leading, 10)
        }
        .aspectRatio(ratio, contentMode: .fit)
        .clipShape(RoundedRectangle(cornerRadius: 8))
        .accessibilityHidden(true)
    }
}

extension ChannelCard {
    var kindText: String {
        switch kind {
        case .personal: "Personal · \(count) \(count == 1 ? "source" : "sources")"
        case .finite: "Lineup · \(count) \(count == 1 ? "title" : "titles")"
        }
    }
}

struct ChannelProgress: View {
    let position: UInt64
    let duration: UInt64?

    var body: some View {
        if position >= 1_000 {
            VStack(alignment: .leading, spacing: 5) {
                if let duration, duration > 0 {
                    ProgressView(value: Double(min(position, duration)), total: Double(duration))
                        .tint(GuideInk.accent)
                        .accessibilityHidden(true)
                    Text("Resume at \(GuideInk.time(position)) of \(GuideInk.time(duration))")
                } else {
                    Text("Resume at \(GuideInk.time(position))")
                }
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(GuideInk.quiet)
        }
    }
}

struct GuideRow: View {
    let card: ChannelCard
    let mode: ChannelModeView?
    var visit: UUID? = nil
    var programme: String? = nil
    var access: SharingAccess? = nil
    let open: () -> Void
    let archive: () -> Void
    @Environment(\.dynamicTypeSize) private var type

    private var saved: ChannelSessionView? {
        mode?.sessions.first { $0.channelId == card.id && $0.kind == card.kind }
    }

    private var note: String? {
        if card.unavailable { return "Unavailable" }
        if card.archived { return "Archived" }
        if mode?.active == card.id && mode?.onThisDevice == false { return "Selected on another device" }
        if saved?.phase == .waiting { return "Waiting for new episodes" }
        if saved?.phase == .needsAttention { return "Needs attention" }
        if saved?.phase == .exhausted { return "Lineup finished" }
        return mode?.active == card.id ? "Selected here" : nil
    }

    var body: some View {
        HStack(spacing: 8) {
            Button(action: card.archived ? archive : open) {
                HStack(spacing: 14) {
                    if !type.isAccessibilitySize {
                        GuideCover(card: card, visit: visit, width: 92)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        Text(card.kindText).font(.caption.weight(.medium)).foregroundStyle(GuideInk.accent)
                        Text(card.title).font(.headline).foregroundStyle(ShellPalette.text)
                        if let access, access.visibility != .owner {
                            Text(access.isOwner ? access.visibility.name : "\(access.visibility.name) · View only")
                                .font(.caption).foregroundStyle(GuideInk.quiet)
                        }
                        if let note { Text(note).font(.subheadline).foregroundStyle(GuideInk.quiet) }
                        if !card.archived, !card.unavailable, let saved, saved.item != nil,
                           saved.phase == .paused || saved.phase == .playing {
                            if let programme { Text(programme).font(.subheadline).foregroundStyle(ShellPalette.text) }
                            ChannelProgress(position: saved.positionMs, duration: saved.durationMs)
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: 54, alignment: .leading)
                }
                .padding(.vertical, 8)
                .contentShape(Rectangle())
                .multilineTextAlignment(.leading)
            }
            .disabled(card.unavailable)
            .buttonStyle(.plain)
            .accessibilityHint(card.archived ? "Restore channel" : "Open programme")
            if card.archived {
                Button("Restore", action: archive).disabled(card.unavailable)
            } else if access?.isOwner != false {
                Menu {
                    Button("Open channel", systemImage: "rectangle.stack", action: open).disabled(card.unavailable)
                    if mode?.active == card.id {
                        Text("Exit the channel to archive it.")
                    } else {
                        Button("Archive channel", systemImage: "archivebox", action: archive).disabled(card.unavailable)
                    }
                } label: {
                    Image(systemName: "ellipsis").frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel("Options for \(card.title)")
            }
        }
    }
}

/// Current, forecast, and editor previews share the same order and time labels.
struct ProgrammeLine: View {
    let row: ChannelRow
    let number: Int
    var prominent = false
    var compact = false
    var source: String?
    var open: (() -> Void)?
    @Environment(BrowseStore.self) private var store: BrowseStore?
    @Environment(\.dynamicTypeSize) private var type
    @State private var details: ChannelArtwork?
    private var art: ChannelArtwork? { row.route == details?.route ? details : nil }

    private var label: some View {
        HStack(alignment: .center, spacing: 12) {
            if !prominent && row.turn == nil {
                Text(String(format: "%02d", number)).font(.caption.monospacedDigit().bold()).foregroundStyle(GuideInk.accent)
            }
            if let key = art?.image, let store, !type.isAccessibilitySize, !compact {
                let width: CGFloat = prominent ? 74 : 46
                BrowseArtwork(key: key, images: store.images, symbol: row.route?.kind == .episode ? "tv" : "film", width: width)
                    .frame(width: width, height: width * 1.5).clipShape(RoundedRectangle(cornerRadius: 6))
            }
            VStack(alignment: .leading, spacing: 6) {
                if let turn = row.turn, row.route != nil {
                    Text(turn.heading(source: source)).font(.caption.bold()).foregroundStyle(GuideInk.accent)
                }
                if let subtitle = art?.subtitle {
                    Text(subtitle).font(.subheadline.weight(.medium)).foregroundStyle(GuideInk.accent)
                }
                Text(row.title ?? "Unavailable programme")
                    .font(prominent ? .title2.weight(.semibold) : .body.weight(.medium)).foregroundStyle(ShellPalette.text)
                if row.route != nil {
                    if !metadata.isEmpty { Text(metadata).font(.subheadline).foregroundStyle(GuideInk.quiet) }
                    if row.locked { Label("Required", systemImage: "lock.fill").font(.caption).foregroundStyle(GuideInk.accent) }
                    ChannelProgress(position: row.resumeMS ?? 0, duration: row.durationMS)
                    if let turn = row.turn, turn.position == turn.count, let note = turn.note {
                        Text(note).font(.caption).foregroundStyle(GuideInk.quiet)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if open != nil && row.route != nil {
                Image(systemName: "info.circle").foregroundStyle(GuideInk.accent).accessibilityHidden(true)
            }
        }
        .multilineTextAlignment(.leading)
        .frame(minHeight: 44)
        .contentShape(Rectangle())
        .task(id: row.route) {
            details = nil
            guard let route = row.route, let features = store?.features else { return }
            let result = await features.channelArtwork(route)
            guard !Task.isCancelled else { return }
            details = result
        }
    }

    var body: some View {
        if let open, row.route != nil {
            Button(action: open) { label }.buttonStyle(.plain).accessibilityHint("Open programme details")
        } else {
            label
        }
    }

    private var metadata: String {
        var parts = [String]()
        if let kind = row.route?.kind { parts.append(kind == .episode ? "Episode" : "Movie") }
        if let ms = row.durationMS, ms > 0 {
            parts.append("\(ms / 60_000 + (ms % 60_000 == 0 ? 0 : 1)) min")
        }
        if row.turn?.independent == true { parts.append("Separate progress") }
        return parts.joined(separator: " · ")
    }
}

extension ChannelTurnPosition {
    var note: String? {
        switch coverage {
        case .complete: return nil
        case .short: return "Fewer episodes are available for this turn."
        case .previewLimit: return "This turn may continue beyond the preview."
        }
    }

    func heading(source: String?) -> String {
        var parts = ["Turn \(number)"]
        if let source, !source.isEmpty { parts.append(source) }
        if coverage == .previewLimit {
            parts.append("Title \(position)")
        } else if count > 1 {
            parts.append("\(position) of \(count)")
        }
        return parts.joined(separator: " · ")
    }
}
