import Foundation

// A transition need not be an hour. An alternative is valid only when
// moving by the offset change gives exactly the same local clock reading.
func otherBroadcastTime(_ date: Date, in zone: TimeZone = .current) -> Date? {
    let before = zone.secondsFromGMT(for: date.addingTimeInterval(-86400))
    let after = zone.secondsFromGMT(for: date.addingTimeInterval(86400))
    guard before > after else { return nil }
    let offset = zone.secondsFromGMT(for: date)
    let delta = offset == before ? before - after : after - before
    let other = date.addingTimeInterval(Double(delta))
    return offset - zone.secondsFromGMT(for: other) == delta ? other : nil
}

func broadcastTime(_ seconds: Int, day: Bool = false, zone: TimeZone = .current) -> String {
    let date = Date(timeIntervalSince1970: Double(seconds))
    var style = Date.FormatStyle(date: day ? .abbreviated : .omitted, time: .shortened)
    style.timeZone = zone
    let label = date.formatted(style)
    guard otherBroadcastTime(date, in: zone) != nil else { return label }
    let minutes = zone.secondsFromGMT(for: date) / 60
    let sign = minutes < 0 ? "−" : "+"
    return label + " " + sign + String(format: "%02d:%02d", abs(minutes) / 60, abs(minutes) % 60)
}

func broadcastEnd(start: Int, end: Int, inferred: Bool?) -> String {
    let first = Date(timeIntervalSince1970: Double(start))
    let last = Date(timeIntervalSince1970: Double(end))
    let sameDay = Calendar.current.isDate(first, inSameDayAs: last)
    let time = broadcastTime(end, day: !sameDay)
    return inferred == true ? time + " (estimated)" : time
}

extension Broadcast.Recording {
    var padded: Bool { start < programme.start || end > programme.end }
    var bookingTime: String {
        let slot = "\(broadcastTime(start, day: true)) – \(broadcastEnd(start: start, end: end, inferred: nil))"
        return padded ? slot + " (with padding)" : slot
    }
}

extension Broadcast {
    struct WatchGroup: Decodable, Sendable {
        let id, lead: String
        let editions: [WatchEdition]
    }

    struct WatchEdition: Decodable, Identifiable, Sendable {
        let id: String
        let position_ms: Int
        let watched, resume: Bool
    }

    struct WatchCard: Identifiable, Sendable {
        let lead: Recording
        let mark: WatchEdition?
        let count: Int
        var id: String { lead.id }
    }

    struct AiringTime: Sendable, Equatable {
        let start, end: Int
        var end_inferred: Bool? = nil
    }

    struct OnAir: Decodable, Sendable {
        let channel, station, number: String
        let now: Int
        let can_record: Bool
        let own_recording: Bool?
        let listings: [Listing]

        struct Listing: Codable, Sendable, Equatable {
            let title: String
            let subtitle: String?
            let start, end: Int
            var end_inferred: Bool? = nil
            var season: Int? = nil
            var episode: Int? = nil

            var label: String {
                var parts = [title]
                if let season, let episode { parts.append("S\(season) E\(episode)") }
                if let subtitle, !subtitle.isEmpty, subtitle != title { parts.append(subtitle) }
                return parts.joined(separator: " · ")
            }
        }

        func playing(_ at: Int) -> Listing? {
            listings.first { $0.start <= at && $0.end > at }
        }

        func following(_ at: Int) -> Listing? {
            let boundary = playing(at)?.end ?? at
            return listings.first { $0.start > at && $0.start >= boundary }
        }
    }

    struct Slot: Identifiable, Sendable {
        let start: Int
        var end: Int
        var shows: [Airing]
        var id: Int { start }
        var duration: Int { end - start }
    }

    struct Receipt {
        let text: String
        var review: String?
    }
}

extension Broadcast.Recorder {
    // Group only editions which the server matched. Every playable edition
    // remains reachable if an older server has no grouping or progress data.
    func cards(genre: String = "") -> [Broadcast.WatchCard] {
        let visible = recordings.filter { $0.playable && (genre.isEmpty || $0.programme.genre == genre) }
        var byID = Dictionary(visible.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        var result = [Broadcast.WatchCard]()
        for job in visible where job.active {
            result.append(.init(lead: job, mark: nil, count: 1))
            byID[job.id] = nil
        }
        for group in shelf ?? [] {
            let marks = group.editions.filter { byID[$0.id] != nil }
            guard let lead = marks.first(where: { $0.id == group.lead }) ?? marks.first,
                  let job = byID[lead.id] else { continue }
            result.append(.init(lead: job, mark: lead, count: marks.count))
            for mark in marks { byID[mark.id] = nil }
        }
        for job in visible where byID[job.id] != nil {
            result.append(.init(lead: job, mark: nil, count: 1))
        }
        return result
    }

    func editions(of id: String) -> [Broadcast.WatchEdition] {
        shelf?.first { $0.editions.contains { $0.id == id } }?.editions ?? []
    }

    var receipt: Broadcast.Receipt {
        guard let saved_rule else { return .init(text: "Recording settings saved.") }
        let jobs = recordings.filter { $0.rule == saved_rule && ($0.active || $0.pending) }
        if let issue = jobs.first(where: { $0.status == "conflict" || $0.problem != nil }) {
            let reason = issue.problem ?? "Tuner conflict"
            return .init(text: "\(issue.label) · \(reason)", review: issue.id)
        }
        let rule = rules.first { $0.id == saved_rule }
        if let issue = rule?.problem { return .init(text: issue) }
        if let next = jobs.first {
            let time = broadcastTime(next.start, day: true)
            let more = jobs.count > 1 ? " · \(jobs.count - 1) more" : ""
            return .init(text: "\(next.guideStatus) · \(next.label) · \(time)\(more)")
        }
        if rule?.schedule.kind == "series" { return .init(text: "Series saved. Waiting for a matching episode.") }
        return .init(text: "Recording settings saved.")
    }
}

extension Broadcast.Guide {
    // Snap by elapsed time, preserving which hour this is at fall-back.
    func anchor(fixed: Bool, calendar: Calendar = .current) -> Int {
        guard !fixed else { return start }
        let local = calendar.dateComponents([.minute, .second], from: Date(timeIntervalSince1970: Double(now)))
        return max(start, now - (local.minute ?? 0) % 30 * 60 - (local.second ?? 0))
    }
}

extension Broadcast.Station {
    func current(_ now: Int) -> Broadcast.Airing? {
        programmes.first { $0.start <= now && $0.end > now }
    }

    func following(_ now: Int) -> Broadcast.Airing? {
        let end = current(now)?.end ?? now
        return programmes.first { $0.start > now && $0.start >= end }
    }

    func gapMinutes(from: Int) -> Int {
        guard let next = programmes.first(where: { $0.start >= from }) else { return 60 }
        return min(60, max(1, (next.start - from) / 60))
    }

    func slots(anchor: Int) -> [Broadcast.Slot] {
        var result = [Broadcast.Slot]()
        let end = anchor + Broadcast.Filter.window
        var cursor = anchor
        for programme in programmes {
            let from = max(anchor, programme.start)
            let until = min(end, programme.end)
            guard from < until else { continue }
            if from > cursor { result.append(.init(start: cursor, end: from, shows: [])) }
            if var last = result.last, !last.shows.isEmpty,
               from < last.end || (from == last.end && last.duration < 720 && until - from < 720) {
                last.end = max(last.end, until)
                last.shows.append(programme)
                result[result.count - 1] = last
            } else {
                result.append(.init(start: from, end: until, shows: [programme]))
            }
            cursor = max(cursor, until)
        }
        if cursor < end { result.append(.init(start: cursor, end: end, shows: [])) }
        return result
    }
}

func airingChoiceLabel(keep: String, skip: String) -> String {
    let title = keep.trimmingCharacters(in: .whitespacesAndNewlines)
    guard (1...16).contains(title.count),
          title.lowercased() != skip.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    else { return "Compare airings" }
    return "Record \(title) instead"
}
