import SwiftUI
import FerrexDesign

struct BroadcastHeading: View {
    let airing: Broadcast.Airing
    let station, moment: String
    let wide: Bool

    var body: some View {
        let layout = wide ? AnyLayout(HStackLayout(spacing: 20)) : AnyLayout(VStackLayout(alignment: .leading, spacing: 14))
        layout {
            BroadcastArt(programme: airing).frame(maxWidth: wide ? 292 : .infinity)
            VStack(alignment: .leading, spacing: 6) {
                Text(moment).font(.subheadline.bold()).foregroundStyle(GuideInk.accent)
                Text(airing.title).font(.title.bold())
                if !airing.context.isEmpty { Text(airing.context).font(.headline) }
                Text(station + " · " + times).font(.callout).foregroundStyle(GuideInk.quiet)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private var times: String {
        let start = broadcastTime(airing.start, day: true)
        let end = broadcastEnd(start: airing.start, end: airing.end, inferred: airing.end_inferred)
        return start + " – " + end
    }
}

struct BroadcastWatchTile: View {
    let card: Broadcast.WatchCard
    let play, details: () -> Void
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let job = card.lead
        VStack(alignment: .leading, spacing: 10) {
            Button(action: details) {
                VStack(alignment: .leading, spacing: 10) {
                    if job.active {
                        HStack(spacing: 12) {
                            if !size.isAccessibilitySize { BroadcastArt(programme: job.programme).frame(width: 92) }
                            VStack(alignment: .leading, spacing: 3) {
                                Text(job.guideStatus).font(.subheadline.bold()).foregroundStyle(GuideInk.accent)
                                if job.status == "recording" {
                                    let end = broadcastEnd(start: job.start, end: job.end, inferred: nil)
                                    Text("Until \(end)").font(.callout).foregroundStyle(GuideInk.quiet)
                                }
                            }
                        }.padding([.horizontal, .top], 14)
                    } else {
                        BroadcastArt(programme: job.programme)
                            .overlay(alignment: .topLeading) { badge }
                            .overlay(alignment: .bottom) { progress }
                    }
                    VStack(alignment: .leading, spacing: 5) {
                        Text(job.label).font(.title3.bold()).lineLimit(size.isAccessibilitySize ? nil : 2)
                        if !job.programme.context.isEmpty {
                            Text(job.programme.context).font(.callout).lineLimit(size.isAccessibilitySize ? nil : 2)
                        }
                        Text(job.byline).font(.caption).foregroundStyle(GuideInk.quiet)
                    }.padding(.horizontal, 14)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .multilineTextAlignment(.leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Open recording details")
            let name = [job.label, job.programme.context].filter { !$0.isEmpty }.joined(separator: " · ")
            let more = card.count > 1 ? "Episodes" : "Details"
            let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout())
            layout {
                Button(action: play) {
                    Label(job.playLabel(mark: card.mark), systemImage: "play.fill").frame(minHeight: 30)
                }
                .buttonStyle(.ferrexFilled).tint(.ferrex(.playAction))
                .accessibilityLabel(Text(job.playLabel(mark: card.mark) + " · " + name))
                Button(more, action: details)
                    .frame(minHeight: 44)
                    .accessibilityLabel(Text(more + " · " + name))
            }
            .font(.callout.weight(.semibold))
            .padding(.horizontal, 12).padding(.bottom, 12)
        }
        .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
    }

    private var badge: some View {
        let title: String? = {
            if card.lead.status != "completed" { return card.lead.guideStatus }
            if card.count > 1 { return "\(card.count) episodes" }
            return card.mark?.watched == true ? "Watched" : nil
        }()
        return Group {
            if let title {
                Text(title).font(.caption.bold()).foregroundStyle(.white)
                    .padding(.horizontal, 10).padding(.vertical, 5)
                    .background(.black.opacity(0.78), in: Capsule()).padding(10)
            }
        }
    }

    @ViewBuilder private var progress: some View {
        if let mark = card.mark, mark.resume, card.lead.duration_ms > 0 {
            ProgressView(value: Double(min(mark.position_ms, card.lead.duration_ms)), total: Double(card.lead.duration_ms))
                .progressViewStyle(.linear).tint(GuideInk.progress)
        }
    }
}

extension Broadcast.Recording {
    var byline: String {
        let date = broadcastTime(start, day: true)
        let flag = shared == true ? "Shared" : (permanent ? "In library" : (protected ? "Protected" : nil))
        return [station, date, flag].compactMap { $0 }.joined(separator: " · ")
    }

    func playLabel(mark: Broadcast.WatchEdition?) -> String {
        if active { return "Watch from beginning" }
        if let mark, mark.resume {
            return "Resume at " + GuideInk.time(UInt64(max(0, mark.position_ms)))
        }
        return mark?.watched == true ? "Watch again" : "Play recording"
    }
}

struct BroadcastActivity: View {
    let job: Broadcast.Recording
    let inspect: () -> Void

    var body: some View {
        Button(action: inspect) {
            VStack(alignment: .leading, spacing: 6) {
                Text(job.guideStatus).font(.subheadline.bold())
                    .foregroundStyle(job.status == "conflict" ? Color.orange : GuideInk.accent)
                Text(job.label).font(.headline)
                if !job.programme.context.isEmpty { Text(job.programme.context).font(.callout) }
                Text(job.byline).font(.caption).foregroundStyle(GuideInk.quiet)
                if let problem = job.problem { Text(problem).font(.callout).foregroundStyle(.orange) }
                if let expiry = job.recover_until {
                    let date = broadcastTime(expiry, day: true)
                    Text("Recover until \(date)").font(.caption)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(14)
            .background(GuideInk.raised, in: RoundedRectangle(cornerRadius: 14))
            .multilineTextAlignment(.leading)
        }
        .buttonStyle(.plain)
        .accessibilityHint("Review recording")
    }
}
