import Foundation

// These are the sentences of the console (crates/ferrex-console), so that the phone, the browser
// and the desktop say the same about a server.

/// Times as people say them, seen from now.
struct ServerClock {
    private let now: Date
    private let calendar: Calendar
    private let hours: (Date) -> String

    /// `hours` writes a time of day, by default as the phone does, with 12 or 24 hours.
    init(now: Date, zone: TimeZone = .current,
         hours: @escaping (Date) -> String = { $0.formatted(date: .omitted, time: .shortened) }) {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        self.now = now
        self.calendar = calendar
        self.hours = hours
    }

    private func read(_ time: String) -> Date? {
        (try? Date(time, strategy: .iso8601))
            ?? (try? Date(time, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
    }

    /// `19:42` today, `yesterday 19:42`, `Monday 19:42` in the last week, and otherwise `3 December`.
    func say(_ time: String) -> String {
        guard let at = read(time) else { return time }
        return said(at)
    }

    private func said(_ at: Date) -> String {
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: at), to: calendar.startOfDay(for: now)).day ?? 0
        switch days {
        case 0: return hours(at)
        case 1: return "yesterday \(hours(at))"
        case 2...6: return "\(written(at, "EEEE")) \(hours(at))"
        default:
            let sameYear = calendar.component(.year, from: at) == calendar.component(.year, from: now)
            return written(at, sameYear ? "d MMMM" : "d MMMM yyyy")
        }
    }

    func since(_ time: String) -> String { "since \(say(time))" }
    func since(_ time: Date) -> String { "since \(said(time))" }

    /// `4 days`: how long ago something began, in the largest unit that fits.
    func lasting(_ time: String) -> String? {
        guard let at = read(time) else { return nil }
        let seconds = Int(max(0, now.timeIntervalSince(at)))
        let units = [(86_400, "day"), (3_600, "hour"), (60, "minute")]
        let (length, unit) = units.first { seconds >= $0.0 } ?? (1, "second")
        return ServerWords.many(seconds / length, unit, unit + "s")
    }

    /// The sentences around it are English, so the names of days are too.
    private func written(_ at: Date, _ format: String) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.dateFormat = format
        return formatter.string(from: at)
    }
}

enum ServerWords {
    /// `12,340`, since long numbers are hard to read otherwise.
    static func count(_ number: Int) -> String {
        number.formatted(.number.locale(Locale(identifier: "en_US")))
    }

    /// `1 film`, `3,412 films`.
    static func many(_ number: Int, _ one: String, _ more: String) -> String {
        "\(count(number)) \(number == 1 ? one : more)"
    }

    /// `Two things need you`. Small numbers read better as words.
    static func needsYou(_ count: Int) -> String {
        let words = ["No", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"]
        return count == 1 ? "One thing needs you" : "\(count < words.count ? words[count] : "\(count)") things need you"
    }

    /// What the Server page has for somebody with these rights.
    static func page(_ rights: AccountPermissions) -> String {
        if rights.allowsAny(AccountPermissions.viewers) { return "How it is, who is watching and what it does" }
        return rights.allowsAny(AccountPermissions.work) ? "How it is and what it does" : "Which scans are running"
    }

    /// Where the browser finds a page of the console. Nil for a direct connection, which only this
    /// app can use, and for whatever else is no web address.
    static func console(_ server: String?, page: String? = nil) -> URL? {
        guard let server, server.hasPrefix("http://") || server.hasPrefix("https://") else { return nil }
        let address = server.hasSuffix("/") ? server : server + "/"
        guard let url = URL(string: address + (page.map { "#" + $0 } ?? "")), let host = url.host() else { return nil }
        // What cannot be in the name of a host is encoded by now.
        return host.isEmpty || host.contains("%") ? nil : url
    }

    /// An older server has none, but a proxy in front of a new one can say the same.
    static func noConsole(at address: URL) -> String {
        let place = address.absoluteString.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        return "The server shows no console at \(place), where settings, backups, people and logs would be. "
            + "It may need an update, or a proxy in front of it may let only the apps through."
    }

    /// Why there is no way to the console from here. Whoever can change that is told how.
    static func noWebAddress(_ rights: AccountPermissions) -> String {
        let way = "This app reaches the server through a direct connection, which no browser can use. "
            + "Open the console on a computer in its network"
        return rights.allows("server:update_settings")
            ? "\(way) and set the server's web address under Network. Then it opens from here too." : "\(way)."
    }
}

extension ServerHealth {
    /// The one sentence above everything else. A notice does not call for anybody.
    var summary: String {
        let calls = needs.filter { $0.calls }.count
        if needs.isEmpty { return "Everything is well." }
        return calls == 0 ? "Running." : "Running. \(ServerWords.needsYou(calls))."
    }

    /// `Running for 4 days · Version 0.208.0`.
    func about(_ clock: ServerClock) -> String {
        [clock.lasting(startedAt).map { "Running for \($0)" }, version.isEmpty ? nil : "Version \(version)"]
            .compactMap { $0 }.joined(separator: " · ")
    }
}

extension ServerNeed {
    /// Since when, and what it means.
    func said(_ clock: ServerClock) -> String {
        guard !since.isEmpty else { return detail }
        return "Since \(clock.say(since)). \(detail)"
    }
}

extension ServerPlayback {
    /// One person with two screens is one person.
    var summary: String {
        switch Set(watching.map(\.user)).count {
        case 0: "Nobody is watching"
        case 1: "One person is watching"
        case let people: "\(people) people are watching"
        }
    }
}

extension ServerViewer {
    /// `Anna · Living room`, or just the name on a device without one.
    var who: String {
        guard let device, !device.isEmpty else { return user }
        return "\(user) · \(device)"
    }

    /// How far they are, from 0 to 1.
    var share: Double? {
        guard let position, let duration, duration > 0 else { return nil }
        return min(max(position / duration, 0), 1)
    }

    /// `0:42:10 of 1:57:00`.
    var place: String? {
        guard let position, let duration else { return nil }
        func said(_ seconds: Double) -> String {
            let whole = Int(max(0, seconds))
            return String(format: "%ld:%02ld:%02ld", whole / 3_600, whole / 60 % 60, whole % 60)
        }
        return "\(said(position)) of \(said(duration))"
    }

    var stopQuestion: String { "Stop \(title)?" }
    var stopConsequence: String {
        "\(user) sees that an administrator stopped it, and can start it again in a minute."
    }
}

extension ServerScan {
    /// `Scanning, 312 of 1,204 folders`.
    var status: String {
        let far = "\(ServerWords.count(done)) of \(ServerWords.many(total, "folder", "folders"))"
        switch state {
        case "waiting": return "The scan begins"
        case "running": return total == 0 ? "Looking for folders" : "Scanning, \(far)"
        case "paused": return "Paused at \(far)"
        // A newer server knows more than these three. The numbers hold for all of them.
        default: return far
        }
    }

    /// How far it is, from 0 to 1. Nobody knows at first.
    var share: Double? { total > 0 ? min(max(Double(done) / Double(total), 0), 1) : nil }

    /// What can be done about it, the first thing first.
    var orders: [ServerScanOrder] {
        switch state {
        case "waiting", "running": [.pause, .stop]
        case "paused": [.resume, .stop]
        default: []
        }
    }
}

extension ServerScanOrder {
    /// The word on its button.
    var word: String {
        switch self {
        case .pause: "Pause"
        case .resume: "Go on"
        case .stop: "Stop"
        }
    }

    /// What it does, for whoever hears the button without the row around it.
    func about(_ library: ServerLibrary) -> String {
        switch self {
        case .pause: "Pause the scan of \(library.name)"
        case .resume: "Go on with the scan of \(library.name)"
        case .stop: "Stop the scan of \(library.name)"
        }
    }
}

extension ServerLibrary {
    /// What the scan looks at, without the part of the path that all its folders share.
    var looksAt: String? {
        guard let now = scan?.now, !now.isEmpty else { return nil }
        guard let folder = folders.first(where: { now.hasPrefix($0 + "/") }) else { return now }
        let rest = now.dropFirst(folder.count + 1)
        return rest.isEmpty ? now : String(rest)
    }
}

extension ServerJobs {
    /// Work besides the scans, which are listed by their library where they are known.
    func others(scans: Bool) -> [ServerWork] {
        work.filter { $0.running + $0.waiting > 0 && !(scans && $0.kind == "scan") }
    }

    /// `14 jobs failed`, if any did.
    var failures: String? {
        let sum = failed.reduce(0) { $0 + $1.count }
        return sum > 0 ? "\(ServerWords.many(sum, "job", "jobs")) failed" : nil
    }
}

extension ServerWork {
    /// `3 running, 41 waiting`.
    var numbers: String {
        [running > 0 ? "\(ServerWords.count(running)) running" : nil, waiting > 0 ? "\(ServerWords.count(waiting)) waiting" : nil]
            .compactMap { $0 }.joined(separator: ", ")
    }
}

extension ServerFailure {
    /// Why it failed. An older server names some reasons only by a code.
    var reason: String {
        if !why.isEmpty { return why }
        switch which["reason"] {
        case "media_match_ambiguous": return "Several titles fit the name equally well"
        case "media_match_not_found": return "No title fits the name"
        case "media_identity_conflict": return "Its ids belong to different titles"
        case "episode_address_not_found": return "The name has no episode number"
        case "": return title
        case let code: return code
        }
    }

    /// `Getting details in Films · 14 times, last 18:12`.
    func about(_ clock: ServerClock) -> String {
        "\(title) in \(library) · \(ServerWords.many(count, "time", "times")), last \(clock.say(at))"
    }
}

extension ServerPart {
    /// Why it has nothing, or nothing newer. Nil if all is as it should be.
    var why: String? {
        if missing { return "This server cannot do that yet" }
        switch trouble {
        case .failed: return "This could not be read. The server is asked again in a moment."
        case .notUnderstood: return "The server and this app do not understand each other. Update the older one."
        case nil: return nil
        }
    }
}

extension ServerLoss {
    func said(_ clock: ServerClock) -> String {
        guard let since else { return "The server does not answer. This fills in as soon as it is back." }
        return "The server does not answer \(clock.since(since)). This is how it was then."
    }
}
