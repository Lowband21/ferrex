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
    private(set) var alternate: Choice?
    private(set) var alternateLabel: String?
    var debugDescription: String { "StoryPauseCard" }

    static func invitation() -> Self {
        Self(heading: "Story", message: "Revisit a scene and come back to this spot.",
             label: "Try Story", choice: .open)
    }

    static func make(_ context: StoryContext, canManage: Bool, includeEarlier: Bool) -> Self? {
        guard var card = primary(context, canManage: canManage, includeEarlier: includeEarlier) else { return nil }
        if case .follow = card.choice, context.recent_ms > 0 {
            card.alternate = .recent
        } else if let phrase = context.followPhrase, card.choice != .follow(phrase) {
            card.alternate = .follow(phrase)
        } else if card.choice == .recent, canManage {
            if context.can_include_earlier, !includeEarlier { card.alternate = .earlier }
            else if context.can_recap_movie == true { card.alternate = .movie }
        }
        card.alternateLabel = switch card.alternate {
        case .follow(let phrase): "Follow “\(phrase)”"
        case .recent: context.replayTitle
        case .earlier: "Recap earlier episodes…"
        case .movie: "Movie so far…"
        default: nil
        }
        return card
    }

    private static func primary(_ context: StoryContext, canManage: Bool, includeEarlier: Bool) -> Self? {
        if let earlier = context.earlier {
            return Self(heading: earlier.moment.label, message: "“\(earlier.text)”",
                        label: "Replay connection", choice: .callback)
        }
        if context.authored {
            return Self(heading: "Story connection", message: context.line.map { "“\($0.text)”" }
                ?? "There’s an earlier scene connected to this moment.", label: "Show me why", choice: .callback)
        }
        if let line = context.line {
            let match = context.callback == nil
            let replay = context.recent_ms > 0
            return Self(heading: "Just said", message: "“\(line.text)”",
                        label: match ? "Show me why" : replay ? context.replayTitle : "Open Story",
                        choice: match ? .callback : replay ? .recent : .open)
        }
        if let phrase = context.recurringPhrase {
            return Self(heading: "In scenes you’ve seen", message: "“\(phrase)” came up in more than one scene.",
                        label: "Follow this thread", choice: .follow(phrase))
        }
        if context.recent_ms > 0 {
            return Self(heading: "Story", message: "Missed a few words?",
                        label: context.replayTitle, choice: .recent)
        }
        if context.recap == nil {
            return Self(heading: "Story", message: "Revisit scenes that led up to this moment.",
                        label: "Catch me up", choice: .recap)
        }
        if canManage, context.can_include_earlier, !includeEarlier {
            return Self(heading: "Story", message: "Already seen the earlier episodes?",
                        label: "Recap earlier episodes…", choice: .earlier)
        }
        if canManage, context.can_recap_movie == true {
            return Self(heading: "Story", message: "Already seen the movie up to here?",
                        label: "Recap the movie so far…", choice: .movie)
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
