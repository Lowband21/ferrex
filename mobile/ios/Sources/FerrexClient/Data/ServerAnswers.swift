import Foundation

// What the server tells about itself (crates/ferrex-console). A newer server may say more, so a
// choice stays the word it came as until somebody has to read it, what is not said takes a default,
// and a row that cannot be read is left out. Only the lists have to be there: without one, nobody
// knows that it is empty.

struct ServerHealth: Decodable, Equatable, Sendable {
    var version = ""
    var startedAt = ""
    /// Where browsers reach the server from other devices, if somebody has set it.
    var address: String?
    var needs: [ServerNeed]

    private enum CodingKeys: String, CodingKey {
        case version, startedAt = "started_at", address, needs
    }

    init(version: String = "", startedAt: String = "", needs: [ServerNeed]) {
        self.version = version
        self.startedAt = startedAt
        self.needs = needs
    }

    init(from decoder: any Decoder) throws {
        let answer = try decoder.container(keyedBy: CodingKeys.self)
        version = answer.text(.version)
        startedAt = answer.text(.startedAt)
        address = answer.maybe(String.self, .address)
        needs = try answer.rows(.needs)
    }
}

/// Something that does not go away by itself.
struct ServerNeed: Decodable, Equatable, Sendable {
    var key = ""
    var weight = ""
    var since = ""
    var title = ""
    var detail = ""
    /// Nil also for one that only a newer app knows.
    var remedy: ServerRemedy?

    /// A notice is good to know. Everything else needs somebody, also what only a newer app can weigh.
    var calls: Bool { weight != "notice" }

    private enum CodingKeys: String, CodingKey {
        case key, weight, since, title, detail, remedy
    }

    init(key: String = "", weight: String = "", since: String = "", title: String = "", detail: String = "",
         remedy: ServerRemedy? = nil) {
        self.key = key
        self.weight = weight
        self.since = since
        self.title = title
        self.detail = detail
        self.remedy = remedy
    }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        key = row.text(.key)
        weight = row.text(.weight)
        since = row.text(.since)
        title = row.text(.title)
        detail = row.text(.detail)
        remedy = row.maybe(ServerToken.self, .remedy).flatMap { ServerRemedy($0) }
    }
}

/// What a phone can offer to do about a need.
enum ServerRemedy: Equatable, Sendable {
    case lookAgain
    /// It is done on this page of the console, in the browser. One of `rights` opens it there.
    case console(page: String, word: String, rights: [String])

    init?(_ remedy: ServerToken) {
        switch remedy["do"] {
        case "look_again": self = .lookAgain
        case "open_setting": self = .console(page: "settings", word: "Open setting", rights: ["server:read_settings"])
        case "open_library" where remedy["id"].isEmpty:
            self = .console(page: "libraries", word: "Add a library", rights: ["libraries:create"])
        case "open_library": self = .console(page: "libraries", word: "Open library", rights: AccountPermissions.libraries)
        case "open_playback": self = .console(page: "playback", word: "Open playback", rights: ["server:read_settings"])
        case "open_jobs": self = .console(page: "jobs", word: "Open jobs", rights: AccountPermissions.work)
        case "open_backups": self = .console(page: "backups", word: "Open backups", rights: AccountPermissions.work)
        case "open_review":
            self = .console(page: "review", word: "Look at them", rights: ["libraries:scan", "libraries:update"])
        case "open_connections": self = .console(page: "connections", word: "Open connections", rights: [])
        default: return nil
        }
    }
}

struct ServerPlayback: Decodable, Equatable, Sendable {
    var watching: [ServerViewer]

    private enum CodingKeys: String, CodingKey { case watching }

    init(watching: [ServerViewer]) { self.watching = watching }
    init(from decoder: any Decoder) throws {
        watching = try decoder.container(keyedBy: CodingKeys.self).rows(.watching)
    }
}

/// Somebody who watches something.
struct ServerViewer: Decodable, Equatable, Sendable {
    /// Goes back as it came to stop them. Servers that cannot stop anybody leave it out.
    var key: ServerToken?
    /// The image behind the title.
    var backdrop: String?
    var user = ""
    var device: String?
    var title = ""
    /// In seconds, as their app last reported it.
    var position: Double?
    var duration: Double?
    /// `Original`, `1080p HDR`, `Sound converted`.
    var plays = ""
    var converted = false
    /// `TrueHD cannot be played there`.
    var why: String?

    private enum CodingKeys: String, CodingKey {
        case key, backdrop, user, device, title, position, duration, plays, converted, why
    }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        key = row.maybe(ServerToken.self, .key)
        backdrop = row.maybe(String.self, .backdrop)
        user = row.text(.user)
        device = row.maybe(String.self, .device)
        title = row.text(.title)
        position = row.maybe(Double.self, .position)
        duration = row.maybe(Double.self, .duration)
        plays = row.text(.plays)
        converted = row.maybe(Bool.self, .converted) ?? false
        why = row.maybe(String.self, .why)
    }
}

struct ServerLibraries: Decodable, Equatable, Sendable {
    var all: [ServerLibrary]

    private enum CodingKeys: String, CodingKey { case all }

    init(from decoder: any Decoder) throws {
        all = try decoder.container(keyedBy: CodingKeys.self).rows(.all)
    }
}

struct ServerLibrary: Decodable, Equatable, Sendable {
    var id = ""
    var name = ""
    /// The paths of its folders.
    var folders: [String] = []
    /// The scan that is going on.
    var scan: ServerScan?

    private enum CodingKeys: String, CodingKey { case id, name, folders, scan }
    private struct Folder: Decodable { let path: String }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        id = row.text(.id)
        name = row.text(.name)
        let folders: [Folder] = (try? row.rows(.folders)) ?? []
        self.folders = folders.map(\.path)
        scan = row.maybe(ServerScan.self, .scan)
    }
}

struct ServerScan: Decodable, Equatable, Sendable {
    /// `waiting`, `running` or `paused`.
    var state = ""
    /// Folders it has looked into, of those it knows so far.
    var done = 0
    var total = 0
    /// The folder it is in.
    var now: String?

    private enum CodingKeys: String, CodingKey { case state, done, total, now }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        state = row.text(.state)
        done = row.maybe(Int.self, .done) ?? 0
        total = row.maybe(Int.self, .total) ?? 0
        now = row.maybe(String.self, .now)
    }
}

/// What somebody wants of a scan.
enum ServerScanOrder: String, Hashable, Sendable {
    case pause, resume, stop
}

struct ServerJobs: Decodable, Equatable, Sendable {
    var work: [ServerWork]
    var failed: [ServerFailure]
    var regular: [ServerTask]

    private enum CodingKeys: String, CodingKey { case work, failed, regular }

    init(from decoder: any Decoder) throws {
        let answer = try decoder.container(keyedBy: CodingKeys.self)
        work = try answer.rows(.work)
        failed = try answer.rows(.failed)
        regular = try answer.rows(.regular)
    }
}

/// How much there is of one kind of work.
struct ServerWork: Decodable, Equatable, Sendable {
    var kind = ""
    var title = ""
    var running = 0
    var waiting = 0

    private enum CodingKeys: String, CodingKey { case kind, title, running, waiting }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        kind = row.text(.kind)
        title = row.text(.title)
        running = row.maybe(Int.self, .running) ?? 0
        waiting = row.maybe(Int.self, .waiting) ?? 0
    }
}

/// Work that failed for the same reason.
struct ServerFailure: Decodable, Equatable, Sendable {
    /// Goes back as it came to have it tried again.
    var which: ServerToken
    var title = ""
    var library = ""
    var count = 0
    var at = ""
    /// The reason in words, which an older server leaves to this app.
    var why = ""

    private enum CodingKeys: String, CodingKey { case which, title, library, count, at, why }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        which = try row.decode(ServerToken.self, forKey: .which)
        title = row.text(.title)
        library = row.text(.library)
        count = row.maybe(Int.self, .count) ?? 0
        at = row.text(.at)
        why = row.text(.why)
    }
}

/// Something that happens again and again, such as the backup.
struct ServerTask: Decodable, Equatable, Sendable {
    var task = ""
    var title = ""
    var running = false

    private enum CodingKeys: String, CodingKey { case task, title, running }

    init(from decoder: any Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        task = row.text(.task)
        title = row.text(.title)
        running = row.maybe(Bool.self, .running) ?? false
    }
}

/// JSON that names something on the server and goes back as it came.
indirect enum ServerToken: Codable, Hashable, Sendable {
    case null
    case flag(Bool)
    case whole(Int64)
    case number(Double)
    case text(String)
    case list([ServerToken])
    case object([String: ServerToken])

    init(from decoder: any Decoder) throws {
        let value = try decoder.singleValueContainer()
        if value.decodeNil() { self = .null }
        else if let flag = try? value.decode(Bool.self) { self = .flag(flag) }
        else if let whole = try? value.decode(Int64.self) { self = .whole(whole) }
        else if let number = try? value.decode(Double.self) { self = .number(number) }
        else if let text = try? value.decode(String.self) { self = .text(text) }
        else if let list = try? value.decode([ServerToken].self) { self = .list(list) }
        else { self = .object(try value.decode([String: ServerToken].self)) }
    }

    func encode(to encoder: any Encoder) throws {
        var value = encoder.singleValueContainer()
        switch self {
        case .null: try value.encodeNil()
        case .flag(let flag): try value.encode(flag)
        case .whole(let whole): try value.encode(whole)
        case .number(let number): try value.encode(number)
        case .text(let text): try value.encode(text)
        case .list(let list): try value.encode(list)
        case .object(let object): try value.encode(object)
        }
    }

    /// The text under a name.
    subscript(name: String) -> String {
        guard case .object(let object) = self, let value = object[name], case .text(let text) = value else { return "" }
        return text
    }

    /// As JSON, always in the same order, so that it can also name something.
    var written: String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return (try? encoder.encode(self)).map { String(decoding: $0, as: UTF8.self) } ?? "null"
    }
}

private extension KeyedDecodingContainer {
    func maybe<Value: Decodable>(_ type: Value.Type, _ key: Key) -> Value? {
        try? decodeIfPresent(type, forKey: key)
    }

    func text(_ key: Key) -> String { maybe(String.self, key) ?? "" }

    /// The rows that can be read. The list itself has to be there.
    func rows<Row: Decodable>(_ key: Key) throws -> [Row] {
        try decode([Readable<Row>].self, forKey: key).compactMap(\.row)
    }
}

private struct Readable<Row: Decodable>: Decodable {
    let row: Row?
    init(from decoder: any Decoder) throws { row = try? Row(from: decoder) }
}
