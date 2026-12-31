import SwiftUI
import FerrexDesign

private let railWidth: CGFloat = 192

struct BroadcastRuler: View {
    let anchor, now: Int

    var body: some View {
        HStack(spacing: 0) {
            Text(Date(timeIntervalSince1970: Double(anchor)), format: .dateTime.weekday().day().month())
                .frame(width: railWidth, alignment: .leading)
            HStack(spacing: 0) {
                ForEach(0..<4, id: \.self) { step in
                    Text(broadcastTime(anchor + 1800 * step))
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .padding(.bottom, 6)
            .overlay(alignment: .bottom) { Divider() }
            .overlay { TimelineCursor(anchor: anchor, now: now, ruler: true) }
        }
        .font(.caption.bold()).foregroundStyle(GuideInk.quiet)
        .monospacedDigit().padding(.vertical, 6)
        .background { FerrexGround() }
        .accessibilityHidden(true)
    }
}

private struct TimelineCursor: View {
    let anchor, now: Int
    var ruler = false

    var body: some View {
        GeometryReader { frame in
            let ratio = CGFloat(now - anchor) / CGFloat(Broadcast.Filter.window)
            if ratio >= 0 && ratio < 1 {
                let x = frame.size.width * ratio
                if ruler {
                    Circle().fill(GuideInk.accent).frame(width: 6, height: 6).position(x: x, y: frame.size.height)
                } else {
                    VStack(spacing: 0) {
                        Rectangle().frame(width: 2, height: 6)
                        Spacer()
                        Rectangle().frame(width: 2, height: 6)
                    }
                    .foregroundStyle(GuideInk.accent)
                    .offset(x: x - 1)
                }
            }
        }
        .allowsHitTesting(false).accessibilityHidden(true)
    }
}

struct BroadcastStationRow: View {
    let station: Broadcast.Station
    let anchor, now: Int
    let grid, fixed, search, canRecord: Bool
    let planned: [String: Broadcast.Recording]
    let choose: (Broadcast.Airing?) -> Void
    let watch: () -> Void
    let timer: (Int) -> Void
    let favourite: (() -> Void)?
    @Environment(\.dynamicTypeSize) private var size

    private var menu: some View {
        HStack(spacing: 6) {
            Button { choose(nil) } label: {
                HStack(spacing: grid ? 6 : 10) {
                    if !size.isAccessibilitySize {
                        ChannelMark(title: station.name, ratio: 1.15).frame(width: grid ? 36 : 46)
                    }
                    VStack(alignment: .leading, spacing: 3) {
                        Text(station.name).font(grid ? .subheadline.weight(.semibold) : .headline)
                            .lineLimit(grid ? 2 : nil)
                        HStack(spacing: 5) {
                            if station.favourite && (grid || favourite == nil) {
                                Image(systemName: "star.fill").foregroundStyle(GuideInk.accent)
                            }
                            if !station.number.isEmpty { Text("CH \(station.number)") }
                            if station.hidden { Text("Hidden") }
                            else if !grid, let group = station.group { Text(group).lineLimit(1) }
                        }.font(.caption).foregroundStyle(GuideInk.quiet)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .multilineTextAlignment(.leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Channel schedule and settings")
            if let favourite, !grid {
                Button(action: favourite) {
                    Image(systemName: station.favourite ? "star.fill" : "star").frame(width: 44, height: 44)
                }
                .accessibilityLabel(station.favourite ? "Remove favourite" : "Add favourite")
            }
            Button(action: watch) {
                Image(systemName: "play.circle.fill").font(.title2).frame(width: 44, height: 44)
            }
            .tint(.ferrex(.playAction))
            .accessibilityLabel("Watch \(station.name) live")
        }
    }

    var body: some View {
        if grid {
            HStack(spacing: 0) {
                menu.frame(width: railWidth)
                GeometryReader { space in
                    let scale = space.size.width / CGFloat(Broadcast.Filter.window)
                    HStack(spacing: 0) {
                        ForEach(station.slots(anchor: anchor)) { slot in
                            let width = CGFloat(slot.duration) * scale
                            cell(slot, width: width)
                                .frame(width: max(0, width - 4), height: space.size.height)
                                .clipped()
                                .frame(width: width, alignment: .leading)
                        }
                    }
                    .overlay { TimelineCursor(anchor: anchor, now: now) }
                }.frame(height: 78)
            }
        } else {
            VStack(alignment: .leading, spacing: 6) {
                menu
                compact
            }
        }
    }

    @ViewBuilder private func cell(_ slot: Broadcast.Slot, width: CGFloat) -> some View {
        if let airing = slot.shows.first, slot.shows.count == 1, width >= 48 {
            listing(airing, width: width, next: false)
        } else if width >= 48 {
            let canSetTimer = slot.shows.isEmpty && canRecord && width > 150 && slot.end > now
            Button {
                if canSetTimer { timer(slot.start) } else { choose(nil) }
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    if slot.shows.isEmpty {
                        Text(width < 108 ? "Gap" : "No listings")
                        if canSetTimer { Text("Set a timer").foregroundStyle(GuideInk.accent) }
                    } else {
                        Text("\(slot.shows.count) shows")
                        if width > 115 { Text(broadcastTime(slot.start)) }
                    }
                }
                .font(.caption).foregroundStyle(GuideInk.quiet)
                .padding(6).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                .background(GuideInk.raised.opacity(0.65), in: RoundedRectangle(cornerRadius: 8))
            }
            .buttonStyle(.plain)
            .accessibilityHint(canSetTimer ? "Set a timer on this channel" : "Open channel schedule")
        } else {
            // A sliver of an airing is never given an overlapping tap target.
            // Its full listing is available through the station button.
            Rectangle().fill(slot.shows.isEmpty ? GuideInk.raised.opacity(0.45) : GuideInk.accent.opacity(0.24))
                .accessibilityHidden(true)
        }
    }

    @ViewBuilder private var compact: some View {
        let present = !fixed && !search
        let available = station.programmes.filter { $0.end > (present ? now : anchor) }
        let current = station.current(now)
        let shows = present ? [current, station.following(now)].compactMap { $0 } : Array(available.prefix(3))
        if shows.isEmpty || (present && current == nil) {
            let canSetTimer = canRecord && (present || anchor + Broadcast.Filter.window > now)
            Button {
                if canSetTimer { timer(present ? now : anchor) } else { choose(nil) }
            } label: {
                Text((present ? "No listing now" : "No listings") + (canSetTimer ? " · Set a timer" : " · Channel schedule"))
                    .font(.callout).frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            }
        }
        ForEach(shows) { airing in
            listing(airing, width: nil, next: present && airing.start > now)
        }
        if available.count > shows.count {
            Button { choose(nil) } label: {
                Label("Full schedule · \(available.count - shows.count) more", systemImage: "list.bullet")
                    .font(.footnote).frame(minHeight: 44)
            }
        }
    }

    private func listing(_ airing: Broadcast.Airing, width: CGFloat?, next: Bool) -> some View {
        Button { choose(airing) } label: {
            BroadcastListing(airing: airing, now: now, match: planned[airing.id],
                             next: next, width: width, showDay: search || fixed)
        }.buttonStyle(.plain)
    }
}

struct BroadcastListing: View {
    let airing: Broadcast.Airing
    let now: Int
    var match: Broadcast.Recording?
    var next = false
    var width: CGFloat?
    var showDay = true
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let current = airing.start <= now && airing.end > now
        let narrow = (width ?? 400) < 170
        let start = broadcastTime(airing.start, day: showDay && width == nil)
        let end = broadcastEnd(start: airing.start, end: airing.end, inferred: airing.end_inferred)
        let compact = (airing.end_inferred == true ? "≈" : "") + broadcastTime(airing.end)
        let times = narrow ? start : start + " – " + (width == nil ? end : compact)
        let phase = current ? "NOW" : (next ? "NEXT" : (airing.new == true ? "NEW" : ""))
        let state = match.map { $0.guideStatus + "   " } ?? ""
        let caption = state + (narrow || match != nil || phase.isEmpty ? "" : phase + "   ") + times
        let brief = match?.status == "recording" ? "REC" : match?.guideStatus
        VStack(alignment: .leading, spacing: 4) {
            Group {
                if width == nil {
                    Text(caption)
                } else {
                    ViewThatFits(in: .horizontal) {
                        Text(caption).fixedSize()
                        if let brief { Text(brief + "   " + start).fixedSize() }
                        Text(brief ?? start).lineLimit(1).minimumScaleFactor(0.78)
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(state + start + " – " + end)
                }
            }
            .font(.caption.bold()).monospacedDigit()
            .foregroundStyle(match?.status == "conflict" ? Color.orange : (current || match != nil ? GuideInk.accent : GuideInk.quiet))
            Text(airing.title).font((width == nil ? Font.body : Font.subheadline).weight(.semibold))
                .lineLimit(size.isAccessibilitySize ? nil : 2)
                .minimumScaleFactor(width == nil ? 1 : 0.9)
            if width == nil, !airing.context.isEmpty, airing.context != phase.capitalized {
                Text(airing.context).font(.caption).lineLimit(size.isAccessibilitySize ? nil : 2).foregroundStyle(GuideInk.quiet)
            }
        }
        .multilineTextAlignment(.leading)
        .frame(maxWidth: .infinity, minHeight: 44, maxHeight: width == nil ? nil : .infinity, alignment: .leading)
        .padding(narrow ? 6 : 10)
        .background(GuideInk.accent.opacity(current ? 0.16 : 0.055))
        .overlay(alignment: .bottomLeading) {
            if current && width == nil && airing.end_inferred != true {
                ProgressView(value: Double(now - airing.start) / Double(max(1, airing.end - airing.start)))
                    .progressViewStyle(.linear).tint(GuideInk.progress)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 9))
    }
}
