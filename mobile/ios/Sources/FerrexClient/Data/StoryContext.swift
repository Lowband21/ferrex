import Foundation

/// A read-only explanation for a single settled clock. A quote can point
/// into the current file before the pause, or to a strictly earlier episode.
/// It is never a playback handle or a source of history.
struct StoryContext: Decodable, CustomDebugStringConvertible {
    struct Quote: Decodable, CustomDebugStringConvertible {
        let source_ms: UInt64
        let season: UInt16?
        let episode: UInt16?
        let text: String
        var debugDescription: String { "StoryQuote" }

        var moment: StoryMoment {
            StoryMoment(until_ms: 1, source_ms: source_ms, season: season, episode: episode)
        }

        var valid: Bool {
            moment.valid && text.utf8.count <= 384 && text.unicodeScalars.count <= 120 && StoryContext.printable(text)
        }
    }

    let season: UInt16?
    let episode: UInt16?
    let dialogue: String
    let line: Quote?
    let earlier: Quote?
    let authored: Bool
    let callback: String?
    let recap: String?
    let thread: String?
    let can_search: Bool
    let suggestions: StoryConnection.Threads?
    let threads: StoryConnection.Threads
    let pause_thread: Int?
    let recent_ms: UInt64
    let can_include_earlier: Bool
    let can_recap_movie: Bool?
    let includes_earlier: Bool
    let earlier_unavailable: Bool?
    var debugDescription: String { "StoryContext" }

    private static func printable(_ text: String) -> Bool {
        !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
            !text.unicodeScalars.contains { scalar in
                CharacterSet.controlCharacters.contains(scalar)
                    || (0x2028...0x202e).contains(scalar.value) || (0x2066...0x2069).contains(scalar.value)
            }
    }

    func valid(at position: UInt64, earlier allowed: Bool) -> Bool {
        func here(_ quote: Quote) -> Bool {
            quote.season == season && quote.episode == episode && quote.source_ms < position
        }
        guard (season == nil) == (episode == nil), (season ?? 0) <= 32_767, (episode ?? 0) <= 32_767,
              recent_ms == 0 || ((1_000...12_000).contains(recent_ms) && recent_ms <= position),
              !can_include_earlier || ((season ?? 0) > 0 && (episode ?? 0) > 0),
              can_recap_movie != true || (season == nil && position >= 1_000),
              !includes_earlier || (allowed && can_include_earlier),
              !authored || callback == nil, threads.valid, threads.phrases.allSatisfy(Self.printable) else { return false }
        if let line, !line.valid || !here(line) { return false }
        if let earlier {
            guard earlier.valid, callback == nil else { return false }
            if !here(earlier) {
                guard let season, let episode, let s = earlier.season, let e = earlier.episode,
                      (s, e) < (season, episode) else { return false }
            }
        }
        if let suggestions {
            guard callback == "no_match", (1...3).contains(suggestions.phrases.count), suggestions.valid,
                  suggestions.phrases.allSatisfy(Self.printable) else { return false }
        }
        return true
    }

    /// In a quiet scene, a known recurrence can stand on its own. It must
    /// never be presented as a connection to the current exchange.
    var recurringPhrase: String? {
        guard can_search, line == nil, earlier == nil, !authored, suggestions == nil else { return nil }
        return threads.phrases.first
    }

    /// The server picks an eligible quotation. A missing or stale hint
    /// can never turn an ordinary search result into a pause card.
    var pausePhrase: String? {
        guard let index = pause_thread, threads.phrases.indices.contains(index),
              can_search, !authored, !includes_earlier, earlier_unavailable != true,
              dialogue == "available", suggestions == nil, callback == nil,
              let line, let earlier, let season = line.season, let episode = line.episode,
              let pastSeason = earlier.season, let pastEpisode = earlier.episode,
              (pastSeason, pastEpisode) < (season, episode) else { return nil }
        let phrase = threads.phrases[index]
        let needle = Self.words(phrase)
        guard needle.split(separator: " ").count >= 2,
              Self.words(earlier.text).contains(needle), Self.words(line.text).contains(needle) else { return nil }
        return phrase
    }

    private static func words(_ text: String) -> String {
        let values = text.lowercased().split(whereSeparator: { !$0.isLetter && !$0.isNumber })
        return " " + values.joined(separator: " ") + " "
    }

    /// Prefer a server-selected alternative. When quoting a line, only
    /// attach a recurring phrase whose words occur together in the exchange.
    var followPhrase: String? {
        guard can_search else { return nil }
        if let first = suggestions?.phrases.first ?? recurringPhrase { return first }
        if let pausePhrase { return pausePhrase }
        let nearby = [line, earlier].compactMap { $0.map { Self.words($0.text) } }
        return threads.phrases.first { phrase in
            let needle = Self.words(phrase)
            return needle.count > 2 && nearby.contains(where: { $0.contains(needle) })
        }
    }

    var replayTitle: String {
        guard recent_ms > 0 else { return "Replay last few seconds" }
        let seconds = (recent_ms + 500) / 1000
        return seconds == 1 ? "Replay last second" : "Replay last \(seconds) seconds"
    }

    var canRetry: Bool { dialogue == "unavailable" || earlier_unavailable == true }

    private var subtitles: String? {
        switch dialogue {
        case "no_track": "No embedded subtitles here. Your server needs to index separate text subtitles."
        case "unsupported": "Story needs timed text. Picture subtitles can’t supply searchable lines."
        case "disabled": "Ask your server admin to enable subtitle reading. Replay and recaps can still work."
        case "restricted": "Story can’t use this subtitle track. Try another text track."
        case "no_lines": "No subtitle lines in these scenes. Pause just after someone finishes speaking."
        case "no_coverage": Self.watch
        default: nil
        }
    }

    private static let watch = "Play a few seconds with Story on. Skipping ahead doesn’t count."
    static let retry = "Couldn’t check this moment. Try an action or check again."

    func guidance(includeEarlier: Bool) -> String {
        if earlier_unavailable == true {
            return "Couldn’t check all earlier episodes. Check again or try searching for a name."
        }
        if canRetry { return Self.retry }
        if includeEarlier {
            return includes_earlier
                ? "Earlier episodes included for this visit. Your watch history stays the same."
                : "No extra scenes available. Story is using only the parts you watched here."
        }
        if authored || earlier != nil { return "An earlier scene connects to this moment. Tap Show me why to revisit it." }
        if recap == "no_coverage" {
            if can_include_earlier { return "Know this series? You can include earlier episodes for this visit." }
            if can_recap_movie == true { return "Already seen the opening? Try Movie reminder, or play a few seconds here." }
            return Self.watch
        }
        if line == nil, let subtitles { return subtitles }
        if can_search, callback != nil, suggestions == nil {
            return line == nil
                ? "Pause after a line of dialogue or enter a name to find earlier scenes."
                : "No earlier match for this line. Replay it or enter a name to follow."
        }
        return "Replay an earlier scene, then come back to this spot."
    }

    var searchReason: String? {
        guard !can_search, !canRetry else { return nil }
        if dialogue == "available" { return "Watch a scene with dialogue and text subtitles, then try again." }
        return subtitles
    }

    var browseReason: String? {
        guard !canRetry, threads.phrases.isEmpty else { return nil }
        return searchReason ?? "A name or phrase needs to recur in separate scenes. You can also type one."
    }

    func reason(_ mode: StoryMode, query: String = "") -> String? {
        // Missing earlier evidence leaves matches uncertain, but the
        // current clock still knows whether there is a recent line.
        guard dialogue != "unavailable" else { return nil }
        let miss: String?
        switch mode {
        case .recent: return recent_ms == 0 ? "Play a few seconds here without seeking, then pause again." : nil
        case .callback: miss = suggestions == nil ? callback : nil
        case .recap: miss = recap
        case .movieSoFar: return nil
        case .thread:
            if let searchReason { return searchReason }
            if !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return nil }
            if can_search, dialogue != "available", thread == "no_recent_line" || thread == "no_dialogue" {
                return "No recent dialogue here. Enter a name or phrase from an earlier scene."
            }
            miss = thread
        }
        switch miss {
        case "no_coverage": return Self.watch
        case "no_dialogue": return subtitles ?? "Play a scene with dialogue and text subtitles."
        case "no_recent_line": return subtitles ?? "Pause within 15 seconds of a spoken line, after it finishes."
        case "no_match":
            if earlier_unavailable == true { return nil }
            if mode == .recap { return "No complete scene to recap yet. Watch a little longer without skipping." }
            if mode == .thread { return "No earlier match for this line. Try entering a name or phrase." }
            return "No earlier match for this line. Try just after a familiar name or phrase."
        default: return nil
        }
    }
}
