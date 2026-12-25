//! What the server remembers about viewing.

section! {
    "history", "Viewing history", "What the server remembers about who watched what.";

    RECORD: bool = "history.record" {
        "Remember what is watched",
        "For the history and statistics that administrators see. Where people stopped in a film is kept either way.",
        Kind::Switch,
        Fallback::Switch(true),
        applies: Applies::AtOnce,
    }
    KEEP: u32 = "history.keep" {
        "Keep it for",
        "Older viewings are removed once a day. 0 keeps everything.",
        Kind::Number { min: 0, max: 3650, unit: "days", automatic: false },
        Fallback::Number(0),
        applies: Applies::AtOnce,
    }
}
