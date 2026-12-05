import Foundation
import FerrexPresentationCore

/// The development composition's catalog: a small, invented library that the
/// development sources answer from, so the app can be walked end to end in
/// the simulator without a server. Every identity is a canonical lowercase
/// UUID, as the shared navigation keys require; nothing here is a real title
/// or a wire format, and none of it is ever shown by the live composition.
enum DevelopmentLibrary {
    /// The development server's address. `.invalid` is reserved (RFC 2606):
    /// it never resolves, so nothing can be dialled by mistake.
    static let server = "https://development.ferrex.invalid"
    static let serverID = "de7e1000-0000-4000-8000-00000000c0de"

    static func id(_ number: Int) -> String {
        let digits = String(number)
        return "de7e1000-0000-4000-8000-" + String(repeating: "0", count: max(0, 12 - digits.count)) + digits
    }

    struct Movie: Sendable {
        let id: String
        let title: String
        let year: String
        let minutes: Int
        let genres: [String]
        let overview: String
    }

    struct Episode: Sendable {
        let id: String
        let season: UInt32
        let number: UInt32
        let title: String
        let overview: String
    }

    struct Season: Sendable {
        let id: String
        let number: UInt32
    }

    struct Series: Sendable {
        let id: String
        let title: String
        let year: String
        let genres: [String]
        let overview: String
        let seasons: [Season]
        let episodes: [Episode]
    }

    static let moviesLibrary = id(901)
    static let showsLibrary = id(902)
    static let libraries = [moviesLibrary, showsLibrary]

    static let movies: [Movie] = [
        Movie(id: id(1), title: "Quiet Harbour", year: "2021", minutes: 104, genres: ["Drama"],
              overview: "A lighthouse keeper's last winter on the island."),
        Movie(id: id(2), title: "Signal Lost", year: "2019", minutes: 97, genres: ["Thriller"],
              overview: "A radio operator hears a voice on a dead frequency."),
        Movie(id: id(3), title: "The Copper Road", year: "2023", minutes: 121, genres: ["Western", "Drama"],
              overview: "Two sisters drive a herd across the mountains."),
        Movie(id: id(4), title: "Glass Orchard", year: "2018", minutes: 88, genres: ["Fantasy"],
              overview: "An orchard whose fruit shows the year it was picked."),
        Movie(id: id(5), title: "Midnight Ferry", year: "2022", minutes: 112, genres: ["Mystery"],
              overview: "Every passenger on the last crossing has a reason to lie."),
        Movie(id: id(6), title: "Low Tide", year: "2020", minutes: 93, genres: ["Comedy"],
              overview: "A seaside town's annual sandcastle contest gets competitive."),
    ]

    static let series: [Series] = [
        Series(id: id(10), title: "Northern Line", year: "2019", genres: ["Drama"],
               overview: "Night trains, and the people who keep them running.",
               seasons: [Season(id: id(11), number: 1), Season(id: id(12), number: 2)],
               episodes: [
                   Episode(id: id(101), season: 1, number: 1, title: "Last Departure", overview: "The final service leaves late."),
                   Episode(id: id(102), season: 1, number: 2, title: "Signal Box", overview: "A fault nobody can find."),
                   Episode(id: id(103), season: 1, number: 3, title: "Terminus", overview: "The line reaches the coast."),
                   Episode(id: id(201), season: 2, number: 1, title: "New Timetable", overview: "Changes no one asked for."),
                   Episode(id: id(202), season: 2, number: 2, title: "Sleeper", overview: "A night in the carriage."),
               ]),
        Series(id: id(20), title: "Field Notes", year: "2022", genres: ["Documentary"],
               overview: "A naturalist's year in four seasons.",
               seasons: [Season(id: id(21), number: 1)],
               episodes: [
                   Episode(id: id(301), season: 1, number: 1, title: "Thaw", overview: "Spring arrives in the valley."),
                   Episode(id: id(302), season: 1, number: 2, title: "Canopy", overview: "Summer from the treetops."),
                   Episode(id: id(303), season: 1, number: 3, title: "Harvest", overview: "Autumn's last light."),
                   Episode(id: id(304), season: 1, number: 4, title: "Frost", overview: "Winter, quietly."),
               ]),
    ]

    static func findMovie(_ id: String) -> Movie? { movies.first { $0.id == id } }
    static func findSeries(_ id: String) -> Series? { series.first { $0.id == id } }

    static func findEpisode(_ id: String) -> (Series, Episode)? {
        for show in series {
            if let episode = show.episodes.first(where: { $0.id == id }) { return (show, episode) }
        }
        return nil
    }

    static func findSeason(_ id: String) -> (Series, Season)? {
        for show in series {
            if let season = show.seasons.first(where: { $0.id == id }) { return (show, season) }
        }
        return nil
    }

    /// Every media identity the catalog holds (restore reads answer from it).
    static var mediaIDs: Set<String> {
        var ids = Set(movies.map(\.id))
        for show in series {
            ids.insert(show.id)
            ids.formUnion(show.seasons.map(\.id))
            ids.formUnion(show.episodes.map(\.id))
        }
        return ids
    }
}
