import Foundation
import FerrexFoundation
@testable import FerrexClient

/// The household of `sample.rs` in ferrex-console, as its server answers.
enum ServerSample {
    /// A Friday, 18:58 in UTC.
    static let now = Date(timeIntervalSince1970: 1_798_225_080)

    static let health = """
    {"version":"0.208.0","started_at":"2026-12-21T09:00:00Z","needs":[
     {"key":"folder:/mnt/media/series-2","weight":"attention","since":"2026-12-25T18:42:00Z",
      "title":"A folder of Series does not answer",
      "detail":"/mnt/media/series-2 cannot be scanned. Its titles stay in the library for now, but they do not play.",
      "remedy":{"do":"look_again"}},
     {"key":"backup:failed","weight":"attention","since":"2026-12-24T03:00:00Z",
      "title":"The last backup could not be made","detail":"The disk is full. The server tries again in an hour.",
      "remedy":{"do":"open_setting","key":"backup.folder"}}]}
    """
    /// The same, once somebody has set where browsers reach the server.
    static func healthAt(_ address: String) -> String {
        health.replacingOccurrences(of: #"{"version""#, with: #"{"address":"\#(address)","version""#)
    }
    static let well = #"{"version":"0.208.0","started_at":"2026-12-21T09:00:00Z","needs":[]}"#

    static func id(_ number: Int) -> String { "00000000-0000-0000-0000-" + String(format: "%012ld", number) }
    static func key(_ number: Int) -> String {
        #"{"user":"\#(id(number))","device":"\#(id(number))","file":"\#(id(number))"}"#
    }

    private static func viewer(_ number: Int, _ user: String, _ device: String, _ title: String, _ more: String) -> String {
        #"{"key":\#(key(number)),"media":"\#(id(number))","backdrop":"\#(id(number))","user":"\#(user)","#
            + #""device":"\#(device)","platform":"ios","title":"\#(title)","duration":7020.0,\#(more)}"#
    }
    static let anna = viewer(1, "Anna", "Living room", "Arrival",
                             #""position":4350.0,"plays":"Original","converted":false,"bit_rate":38000000"#)
    static let ben = viewer(2, "Ben", "Pixel 9", "Spirited Away",
                            #""position":2900.0,"plays":"1080p, HDR kept","converted":true,"#
                                + #""why":"The connection carries 18 Mb/s","speed":2.4"#)
    static let clara = viewer(3, "Clara", "Study", "The Truman Show",
                              #""position":380.0,"plays":"Sound converted","converted":false,"why":"TrueHD cannot be played there""#)
    static func playback(_ watching: String...) -> String {
        #"{"watching":[\#(watching.joined(separator: ","))],"conversions":1,"room":4,"converters":[],"testing":false}"#
    }

    static func scan(_ state: String) -> String {
        #"{"state":"\#(state)","since":"2026-12-25T18:56:00Z","done":312,"total":1204,"#
            + #""now":"/mnt/media/films/Paddington 2 (2017)","problems":2}"#
    }
    static func libraries(_ scan: String = "null") -> String {
        """
        {"all":[
         {"id":"\(id(21))","name":"Children","kind":"films","on":true,
          "folders":[{"path":"/mnt/archive/children","wrong":null,"bytes":1,"disk":1}],"scan":null,"ended":[]},
         {"id":"\(id(20))","name":"Films","kind":"films","on":true,
          "folders":[{"path":"/mnt/media/films","wrong":null,"bytes":1,"disk":0}],"scan":\(scan),"ended":[]}],
         "disks":[{"place":"/mnt/media","size":2,"free":1}]}
        """
    }

    static let which = #"{"kind":"metadata","library":"1","reason":"media_match_ambiguous"}"#
    static let jobs = """
    {"work":[
      {"kind":"scan","title":"Reading folders","running":3,"waiting":41,"later":0,"failed":0,"done":1204,"now":[]},
      {"kind":"metadata","title":"Getting details","running":6,"waiting":212,"later":0,"failed":14,"done":1204,"now":[]}],
     "failed":[{"which":\(which),"title":"Getting details","library":"Films","count":14,"at":"2026-12-25T17:12:00Z",
      "about":["/mnt/media/films/The Fall/The.Fall.1080p.mkv"]}],
     "regular":[{"task":"backup","title":"Backup","help":"Copies the database.","running":false,"failed":false}]}
    """
    static let idle = #"{"work":[],"failed":[],"regular":[]}"#

    static func answer(_ data: String) -> NativeResponse {
        NativeResponse(status: 200, body: Data(#"{"status":"success","data":\#(data)}"#.utf8))
    }

    static func refusal(_ status: Int, _ message: String) -> NativeResponse {
        NativeResponse(status: status, body: Data(#"{"error":{"message":"\#(message)","status":\#(status)}}"#.utf8))
    }

    static func read<Known: Decodable>(_ data: String, as type: Known.Type = Known.self) throws -> Known {
        try JSONDecoder().decode(Known.self, from: Data(data.utf8))
    }
}

/// The server of the sample. A path without an answer is one that an older server does not have.
@MainActor
final class ServerFakeSource: ServerSource {
    let json = FakeJSONServer()

    func ask(_ request: NativeRequest) async throws -> NativeResponse { try await json.send(request) }

    func answers(health: String? = ServerSample.health,
                 playback: String? = ServerSample.playback(ServerSample.anna, ServerSample.ben),
                 libraries: String? = ServerSample.libraries(ServerSample.scan("running")),
                 jobs: String? = ServerSample.jobs) {
        let all = [Self.health: health, Self.playback: playback, Self.libraries: libraries, Self.jobs: jobs]
        for (path, data) in all {
            if let data { json.answer(path, ServerSample.answer(data)) }
        }
    }

    static let health = "api/v1/admin/health"
    static let playback = "api/v1/admin/playback"
    static let libraries = "api/v1/admin/libraries"
    static let jobs = "api/v1/admin/jobs"
    static let stop = "api/v1/admin/playback/stop"
}

/// The server's own address, where a browser finds the console or not. Nil is no answer at all.
@MainActor
final class ServerFakeSite {
    var status: Int?
    private(set) var visited: [URL] = []

    func visit(_ address: URL) -> Int? {
        visited.append(address)
        return status
    }
}

/// Time that goes by only when a test says so.
@MainActor
final class ServerFakeTime {
    private(set) var passed: Double = 0
    var now: Date { ServerSample.now.addingTimeInterval(passed) }

    func pass(_ seconds: Double) { passed += seconds }

    func wait(_ seconds: Double) async throws {
        let due = passed + seconds
        while passed < due { try await Task.sleep(for: .milliseconds(1)) }
    }
}
