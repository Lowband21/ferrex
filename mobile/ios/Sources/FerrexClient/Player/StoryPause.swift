import Foundation

/// A snapshot binds a reply to this player installation, language selection
/// and clock. Held panels have their own token distinct from a public pause.
struct StoryPausePoint: Equatable, CustomDebugStringConvertible {
    var debugDescription: String { "StoryPausePoint" }
    let source: StorySource
    let attempt: UUID
    let position: UInt64
    let captions: String?
    let audio: String?
    let includeEarlier: Bool
    let held: Bool
}

struct StoryPauseCard: Identifiable, CustomDebugStringConvertible {
    enum Choice: Equatable, CustomDebugStringConvertible {
        case open, callback, recent, recap, earlier, movie
        case follow(String)
        var debugDescription: String { "StoryShortcut" }
    }
    let id = UUID()
    let heading: String
    let message: String
    let label: String
    let choice: Choice
    private(set) var canRead = false
    private(set) var alternate: Choice?
    private(set) var alternateLabel: String?
    var debugDescription: String { "StoryPauseCard" }

    static func invitation() -> Self {
        Self(heading: "Story", message: "Revisit a scene and come back to this spot.",
             label: "Try Story", choice: .open)
    }

    static func make(_ context: StoryContext, canManage: Bool, includeEarlier: Bool,
                     reveal: Bool = false) -> Self? {
        if context.authored {
            return Self(heading: "Story", message: "A saved link starts here.",
                        label: "Replay linked scene", choice: .callback)
        }
        guard !includeEarlier, !context.includes_earlier, !context.canRetry else { return nil }
        if let earlier = context.earlier, let phrase = context.pausePhrase {
            // Drawing attention to a name can give away a connection.
            // Before the tap only the source and actions leave this method.
            var card = Self(heading: earlier.moment.label, message: reveal ? "“\(earlier.text)”" : "",
                            label: "Replay earlier line", choice: .callback)
            if !reveal {
                card.canRead = true
                card.alternateLabel = "Read line"
                return card
            }
            card.alternate = .follow(phrase)
            card.alternateLabel = "Follow “\(phrase)”"
            return card
        }
        guard canManage, context.recent_ms == 0, context.recap == "no_coverage" else { return nil }
        if context.can_include_earlier {
            return Self(heading: "Catch me up", message: "Choose what to include for this visit.",
                        label: "Recap earlier episodes…", choice: .earlier)
        }
        if context.can_recap_movie == true {
            return Self(heading: "Catch me up", message: "Choose what to include for this visit.",
                        label: "Recap from the start…", choice: .movie)
        }
        return nil
    }
}

/// Only an explicit, still-current response can extend the replay boundary.
struct StoryConfirmation: Identifiable, CustomDebugStringConvertible {
    var debugDescription: String { "StoryConfirmation" }
    enum Kind { case earlier, movie }
    let id = UUID()
    let kind: Kind
    let token: UUID
    let position: UInt64
    let recap: Bool

    var title: String {
        switch kind {
        case .earlier: "Seen the earlier episodes?"
        case .movie: "Seen this movie up to here?"
        }
    }

    var explanation: String {
        switch kind {
        case .earlier:
            "For this visit, Story can use up to six earlier regular episodes. It still skips gaps in this episode. Your watch history won’t change."
        case .movie:
            "For one recap, Story can use the movie from the start through \(StoryMoment.timestamp(position)), including parts you skipped. Your watch history won’t change."
        }
    }
    var action: String {
        if kind == .movie { return "Recap through \(StoryMoment.timestamp(position))" }
        return recap ? "Include and play recap" : "Include earlier episodes"
    }
}
