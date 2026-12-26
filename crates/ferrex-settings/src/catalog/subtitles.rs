//! Searching what people say in a film.

section! {
    "subtitles", "Subtitle search", "Finds films by what is said in them. The text of the subtitles is stored for that.";

    INDEX: bool = "subtitles.search.enabled" {
        "Search in subtitles",
        "Reads the subtitles of every film and episode, which takes a while the first time.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    STORY: bool = "subtitles.story.embedded" {
        "Read dialogue for Story",
        "When a viewer asks for a replay or a thread, Story can read embedded subtitles from watched intervals without building an index. Temporary replays can include captions.",
        Kind::Switch,
        Fallback::Switch(true),
        applies: Applies::AtOnce,
    }
    EMBEDDED: bool = "subtitles.search.embedded" {
        "Subtitles inside video files",
        "Text subtitles only. Subtitles that are pictures are skipped.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    SIDECAR: bool = "subtitles.search.beside" {
        "Subtitle files beside a video",
        "SubRip and WebVTT files.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    LANGUAGES: Vec<String> = "subtitles.search.languages" {
        "Languages",
        "Two-letter codes such as en or de. Leave it empty for all languages.",
        Kind::List { of: Item::Text },
        Fallback::List(&[]),
    }
    LARGEST_FILE: Size = "subtitles.search.largest" {
        "Largest subtitle",
        "Larger ones are skipped.",
        Kind::Size { min: 1 << 10, max: 256 << 20 },
        Fallback::Text("4 MB"),
        level: Level::Advanced,
    }
    MOST_LINES: usize = "subtitles.search.lines" {
        "Lines per film",
        "The rest of a longer subtitle is not searched.",
        Kind::Number { min: 100, max: 1_000_000, unit: "lines", automatic: false },
        Fallback::Number(20_000),
        level: Level::Advanced,
    }
    LINE_LENGTH: usize = "subtitles.search.line_length" {
        "Characters per line",
        "Longer lines are cut.",
        Kind::Number { min: 80, max: 100_000, unit: "characters", automatic: false },
        Fallback::Number(4_000),
        level: Level::Advanced,
    }
    SNIPPET: u16 = "subtitles.search.snippet" {
        "Characters shown in results",
        "How much of a line a search result shows.",
        Kind::Number { min: 40, max: 2_000, unit: "characters", automatic: false },
        Fallback::Number(320),
        level: Level::Advanced,
    }
    PATIENCE: Duration = "subtitles.search.give_up" {
        "Give up on a file after",
        "Reading subtitles from a slow disk can take longer.",
        Kind::Time { min: 1_000, max: 3_600_000 },
        Fallback::Text("15s"),
        level: Level::Advanced,
    }
    AT_ONCE: usize = "subtitles.search.at_once" {
        "Files at the same time",
        "More is faster and reads the disks more.",
        Kind::Number { min: 1, max: 32, unit: "files", automatic: false },
        Fallback::Number(1),
        level: Level::Advanced,
    }
    REDACT: bool = "subtitles.search.redact" {
        "Leave out personal details",
        "Removes what the switches below name before anything is stored.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    REDACT_EMAILS: bool = "subtitles.search.redact_emails" {
        "Leave out email addresses",
        "Also in home videos and recordings.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    REDACT_PHONES: bool = "subtitles.search.redact_phones" {
        "Leave out phone numbers",
        "Anything that looks like a phone number.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    REDACT_LINKS: bool = "subtitles.search.redact_links" {
        "Leave out secrets in links",
        "Keys and passwords that are part of a web address.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    REDACT_TOKENS: bool = "subtitles.search.redact_tokens" {
        "Leave out access tokens",
        "Text that looks like a key for a program.",
        Kind::Switch,
        Fallback::Switch(true),
        level: Level::Advanced,
    }
    REDACT_MORE: Vec<String> = "subtitles.search.redact_more" {
        "Leave out more",
        "Regular expressions for anything else that must not be stored.",
        Kind::List { of: Item::Text },
        Fallback::List(&[]),
        level: Level::Advanced,
        private: true,
    }
}
