import Foundation
import FerrexFoundation
import FerrexConnectFfi

// Wire times are Unix seconds. Only Ferrex identities, never provider URLs,
// are available to the guide, the recorder and the native player.
enum Broadcast {
    enum Access: Equatable, Sendable {
        case hidden, recordings, live
    }

    struct Guide: Decodable, Sendable {
        let version, now, start, end, total: Int
        let initializing: Bool?
        let recordings_available: Bool?
        var read_only: Bool? = nil
        var checks_airing: Bool? = nil
        var access: Access {
            guard version == 1 else { return .hidden }
            if !sources.isEmpty { return .live }
            return recordings_available == true ? .recordings : .hidden
        }
        var hasRecorder: Bool { access != .hidden }
        let channels: [Station]
        let sources: [Source]
    }
    struct Source: Decodable, Identifiable, Sendable {
        let id, name: String
        let problem: String?
        let streams: Int?
        let in_use: Int
        func usage(loading: Bool) -> String {
            guard let streams else { return "\(in_use) in use" }
            if streams == 0 && loading && problem == nil { return "Loading…" }
            return streams > 0 ? "\(in_use) of \(streams) streams in use" : "Unavailable"
        }
        let can_record: Bool
    }
    struct Station: Decodable, Identifiable, Sendable {
        let id, source, name, number: String
        let group: String?
        let favourite, hidden: Bool
        let order: Int?
        let programmes: [Airing]
        var label: String { number.isEmpty ? name : "\(number)  \(name)" }
        var preference: Preference { Preference(favourite: favourite, hidden: hidden, order: order) }
    }
    struct Airing: Decodable, Identifiable, Sendable {
        let id, title, genre: String
        let subtitle, description: String?
        let start, end: Int
        let season, episode: Int?
        let new: Bool?
        let categories: [String]
        var end_inferred: Bool? = nil
        var episodic: Bool { episode != nil || genre == "series" }
        var airTime: OnAir.Listing {
            .init(title: title, subtitle: subtitle, start: start, end: end,
                  end_inferred: end_inferred, season: season, episode: episode)
        }
        var context: String {
            var pieces = [String]()
            if let season, let episode { pieces.append("S\(season) E\(episode)") }
            if let subtitle, subtitle != title { pieces.append(subtitle) }
            if let new { pieces.append(new ? "New" : "Repeat") }
            return pieces.joined(separator: " · ")
        }
    }
    struct BookedAiring: Codable, Equatable, Sendable {
        let id, programme, revision: String
        let start, end: Int

        func matches(_ row: Recording) -> Bool {
            id == row.id && programme == row.programme.id && start == row.start && end == row.end
        }
    }
    struct AiringChoice: Codable, Identifiable, Sendable {
        let record, skip: BookedAiring
        var id: String { skip.id }
        var command: Command { Command(op: "record_instead", choice: self) }
    }
    struct Recorder: Decodable, Sendable {
        let now: Int
        let storage: Disk
        let rules: [Rule]
        let recordings: [Recording]
        let destinations: [Destination]
        let shelf: [WatchGroup]?
        let saved_rule: String?
        var read_only: Bool? = nil
        var choices: [AiringChoice]? = nil

        func alternatives(_ row: Recording) -> [AiringChoice] {
            guard read_only != true, row.shared != true, row.status == "conflict" else { return [] }
            return (choices ?? []).filter { choice in
                choice.record.matches(row) && recordings.contains { other in
                    other.status == "upcoming" && !other.protected && other.shared != true && choice.skip.matches(other)
                }
            }
        }

        // Include timers and stations opened outside today's guide window.
        func recordingOn(_ channel: String, current: String?) -> Recording? {
            recordings.lazy.filter {
                $0.channel == channel && $0.shared != true && $0.status == "recording"
            }.max { left, right in
                let a = left.programme.id == current, b = right.programme.id == current
                return a == b ? left.start < right.start : b
            }
        }

        var byAiring: [String: Recording] {
            var result = [String: Recording]()
            for row in recordings where row.active || row.pending {
                if result[row.programme.id]?.active != true { result[row.programme.id] = row }
            }
            return result
        }
    }
    struct Disk: Decodable, Sendable {
        let used, quota, available, trash_hours: Int
        let problem: String?
    }
    struct Destination: Decodable, Identifiable, Sendable {
        let id, name: String
        let series: Bool
        let sources: [String]
    }
    struct Rule: Decodable, Identifiable, Sendable {
        let id, channel, source, title: String
        let problem: String?
        let schedule: Schedule
        let options: Options
    }
    struct Recording: Decodable, Identifiable, Sendable {
        let id, source, rule, channel, station, status: String
        let programme: Airing
        let start, end, bytes, duration_ms: Int
        let recover_until: Int?
        let problem: String?
        let protected, permanent: Bool
        let shared: Bool?
        let media: Publication?
        let overlaps: [String]?
        var label: String { programme.title }
        var guideStatus: String {
            switch status {
            case "recording": "Recording now"
            case "upcoming": "Scheduled"
            case "finalizing": "Finishing"
            default: status.capitalized
            }
        }
        var playable: Bool { active || (media != nil && (status == "partial" || status == "completed")) }
        var pending: Bool { status == "upcoming" || status == "conflict" }
        var active: Bool { status == "recording" || status == "finalizing" }
        var protectionChange: Command? {
            guard shared != true, !permanent, status != "deleted", media != nil || pending || active || protected else { return nil }
            return Command(op: "protect", recording: id, protected: !protected)
        }
    }
    struct Publication: Decodable, Sendable {
        let file, library, item: String
        let series: String?
        var reference: ContentId { ContentId(kind: series == nil ? .movie : .episode, mediaId: item) }
    }
    struct Schedule: Codable, Sendable, Equatable {
        let kind: String
        var programme: String?
        var new_only: Bool?
        var title: String?
        var start: Int?
        var end: Int?
        var zone: String?
        var weekdays: [Int]?
        var seconds: Int?
    }
    struct Options: Codable, Sendable, Equatable {
        var before = 0
        var after = 0
        var priority = 0
        var keep_latest: Int?
        var keep_days: Int?
        var destination: String?
        var allow_repeats = false
    }
    struct Preference: Encodable, Sendable {
        var favourite, hidden: Bool
        var order: Int?
    }
    struct Command: Encodable, Sendable {
        let op: String
        var channel: String?
        var preference: Preference?
        var request: String?
        var schedule: Schedule?
        var options: Options?
        var rule: String?
        var new_only: Bool?
        var recording: String?
        var protected: Bool?
        var library: String?
        var expected_airing: OnAir.Listing?
        var choice: AiringChoice?
    }
    struct Draft: Identifiable, Equatable {
        let id = UUID()
        let channel, source: String
        var title: String
        let episodic: Bool
        var schedule: Schedule
        var rule: String?
        var options = Options()
        var start = Date(timeIntervalSince1970: floor(Date.now.timeIntervalSince1970 / 60) * 60)
        var minutes = 60
        var days: Set<Int> = []
        var stationName: String?
        var listing: AiringTime?
        var expectedAiring: OnAir.Listing?

        // Timers repeat at their local start and keep the elapsed length,
        // including on days the clock changes or the end falls after midnight.
        var end: Date {
            get { start.addingTimeInterval(Double(minutes * 60)) }
            set {
                let elapsed = Int((newValue.timeIntervalSince(start) / 60).rounded())
                minutes = min(1440, max(1, elapsed))
            }
        }

        var seriesDestination: Bool {
            schedule.kind == "timer" ? (rule == nil ? !days.isEmpty : schedule.weekdays?.isEmpty == false) : episodic
        }

        var command: Command {
            if let rule {
                return Command(op: "revise", options: options, rule: rule,
                               new_only: schedule.kind == "series" ? schedule.new_only : nil)
            }
            var plan = schedule
            if plan.kind == "timer" {
                plan.title = title.trimmingCharacters(in: .whitespacesAndNewlines)
                plan.start = Int(start.timeIntervalSince1970)
                plan.end = Int(start.timeIntervalSince1970) + minutes * 60
                plan.weekdays = days.sorted()
                plan.zone = TimeZone.current.identifier
            }
            if plan.kind == "now", listing == nil, expectedAiring == nil { plan.seconds = 3600 }
            return Command(op: "schedule", channel: channel, request: id.uuidString.lowercased(),
                           schedule: plan, options: options, expected_airing: expectedAiring)
        }
    }
    struct Tune: Encodable, Identifiable, Sendable {
        var channel: String?
        var recording: String?
        let title: String
        var id: String { channel ?? recording ?? "" }
        var unavailableMessage: String {
            channel == nil ? "This recording isn’t ready for playback. Try again in a moment." :
                "No stream is available for this channel. Close another stream or try again later."
        }
        enum CodingKeys: String, CodingKey { case kind, channel, recording }

        func encode(to encoder: Encoder) throws {
            var keyed = encoder.container(keyedBy: CodingKeys.self)
            if let channel, recording == nil {
                try keyed.encode("channel", forKey: .kind)
                try keyed.encode(channel, forKey: .channel)
            } else if let recording, channel == nil {
                try keyed.encode("recording", forKey: .kind)
                try keyed.encode(recording, forKey: .recording)
            } else {
                throw NativeRequestError.undecodable
            }
        }
    }
    struct Ticket: Decodable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
        let screen, key: UUID
        let fromStart: Bool
        var description: String { "Broadcast ticket" }
        var debugDescription: String { description }
        enum CodingKeys: String, CodingKey { case id, manifest, start_at_beginning }

        func observation(_ position: Int?) -> [NativeRequest.QueryItem] {
            guard fromStart, let position, position > 0 else { return [] }
            return [.init("position_ms", String(position))]
        }

        init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            let id = try values.decode(UUID.self, forKey: .id)
            let path = try values.decode(String.self, forKey: .manifest)
            let prefix = "/api/v1/live/screens/\(id.uuidString.lowercased())/index.m3u8?key="
            guard path.hasPrefix(prefix), let key = UUID(uuidString: String(path.dropFirst(prefix.count))),
                  path == prefix + key.uuidString.lowercased() else { throw NativeRequestError.undecodable }
            screen = id
            self.key = key
            fromStart = try values.decode(Bool.self, forKey: .start_at_beginning)
        }
    }
    struct Signal: Decodable, Sendable {
        let ended: Bool
        let problem: String?
        let duration_ms: Int
        let first_ms: Int?
        let air: OnAir?

        func playhead(date: Date?, behind: Int, elapsed: Int) -> Int? {
            guard let air else { return nil }
            if let date { return Int(date.timeIntervalSince1970) }
            let edge = first_ms.map { ($0 + duration_ms) / 1000 } ?? air.now
            return min(edge - max(behind, 0), air.now) + (ended ? 0 : max(0, elapsed))
        }
    }
    struct Filter: Equatable {
        var search = ""
        var favourites = false
        var hidden = false
        var start: Int?
        var offset = 0
        static let pageSize = 40
        static let window = 2 * 3600

        func showings(of title: String) -> Filter {
            let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
            return Filter(search: String(trimmed.unicodeScalars.prefix(160)), hidden: hidden)
        }

        func adjacent(index: Int, delta: Int, total: Int) -> (page: Filter, index: Int)? {
            guard delta == 1 || delta == -1, total > 1, offset >= 0, offset < total,
                  index >= 0, index < total - offset else { return nil }
            let step = offset + index + delta
            let next = step < 0 ? total - 1 : (step == total ? 0 : step)
            var page = self
            page.offset = next / Self.pageSize * Self.pageSize
            return (page, next % Self.pageSize)
        }

        var items: [NativeRequest.QueryItem] {
            var result: [NativeRequest.QueryItem] = [
                .init("q", search.trimmingCharacters(in: .whitespacesAndNewlines)),
                .init("favourites", String(favourites)), .init("show_hidden", String(hidden)),
                .init("offset", String(offset)), .init("limit", String(Self.pageSize))
            ]
            if let start {
                result.append(.init("start", String(start)))
                result.append(.init("end", String(start + Self.window)))
            }
            return result
        }
    }
}

/// A fresh request uses the same verified connection as the rest of Browse.
/// Decoder errors, network strings, signed URLs and server paths stay private.
@MainActor
struct BroadcastService {
    let features: LiveFeatureData
    let session: FeatureSession

    private func read<T: Decodable & Sendable>(_ request: NativeRequest) async throws -> T {
        let data = try features.current(session)
        var request = request
        request.maximumResponseBytes = 24 * 1024 * 1024
        request.replayAfterRefresh = request.method == .get
        let response = try await data.send(request)
        try data.requireCurrent(session)
        _ = try response.requireSuccess()
        let value: T = try await Task.detached(priority: .userInitiated) {
            let answer: NativeEnvelope<T> = try response.decodeJSON()
            guard answer.status == "success" else { throw NativeRequestError.undecodable }
            return answer.data
        }.value
        try data.requireCurrent(session)
        return value
    }
    /// No station listings, even on older servers that round the limit up
    /// to one. A missing optional feature must not affect personal channels.
    func access() async -> Broadcast.Access {
        let query: [NativeRequest.QueryItem] = [
            .init("limit", "0"), .init("channel", "00000000-0000-0000-0000-000000000000")
        ]
        let guide: Broadcast.Guide? = try? await read(NativeRequest(path: "api/v1/live/guide", query: query, evidence: []))
        return guide?.access ?? .hidden
    }

    func guide(_ filter: Broadcast.Filter) async throws -> Broadcast.Guide {
        let answer: Broadcast.Guide = try await read(NativeRequest(path: "api/v1/live/guide", query: filter.items,
                                                                   evidence: .accessRefusal))
        guard answer.version == 1 else { throw NativeRequestError.undecodable }
        return answer
    }
    func recordings(_ action: Broadcast.Command? = nil) async throws -> Broadcast.Recorder {
        if let action {
            guard session.fullAccess else { throw NativeRequestError.stale }
            return try await read(NativeRequest(.post, path: "api/v1/live/recordings",
                                                body: .json(try JSONEncoder().encode(action)), evidence: .accessRefusal))
        }
        return try await read(NativeRequest(path: "api/v1/live/recordings", evidence: .accessRefusal))
    }
    func route(_ publication: Broadcast.Publication) async throws -> BrowseDetailRoute {
        let data = try features.current(session)
        let id = publication.reference
        let result = try await data.resolve([id], in: session)
        try data.requireCurrent(session)
        guard let item = result[id], item.libraryId == publication.library, let route = item.detailRoute else {
            throw NativeRequestError.stale
        }
        return route
    }
    func tune(_ source: Broadcast.Tune) async throws -> Broadcast.Ticket {
        try await read(NativeRequest(.post, path: "api/v1/live/screens",
                                     body: .json(try JSONEncoder().encode(source)), evidence: .accessRefusal))
    }
    func renew(_ ticket: Broadcast.Ticket, position: Int?) async throws -> Broadcast.Signal {
        try await read(NativeRequest(.post, path: "api/v1/live/screens/\(ticket.screen.uuidString.lowercased())",
                                     query: ticket.observation(position), evidence: .accessRefusal))
    }
    func release(_ ticket: Broadcast.Ticket, position: Int? = nil) async {
        guard let data = try? features.current(session) else { return }
        var request = NativeRequest(.delete, path: "api/v1/live/screens/\(ticket.screen.uuidString.lowercased())",
                                    query: ticket.observation(position), evidence: .accessRefusal)
        request.replayAfterRefresh = false
        _ = try? await data.send(request)
    }
}
