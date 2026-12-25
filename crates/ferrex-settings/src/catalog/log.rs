//! What the server writes down.

section! {
    "log", "Log", "How much the server writes down about its work.";

    LEVEL: String = "log.level" {
        "Detail",
        "More detail helps to find a fault and makes the log grow faster.",
        Kind::Choice { of: &[
            Choice { value: "error", title: "Errors only" },
            Choice { value: "warn", title: "Warnings" },
            Choice { value: "info", title: "Normal" },
            Choice { value: "debug", title: "Detailed" },
            Choice { value: "trace", title: "Everything" },
        ] },
        Fallback::Text("info"),
        applies: Applies::AtOnce,
    }
    FILTER: Option<String> = "log.filter" {
        "Filter",
        "Detail for single parts, such as ferrex_core::domain::scan=debug. It goes before the detail above.",
        Kind::Text { optional: true },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        level: Level::Advanced,
        older: [OlderName::Same("RUST_LOG")],
    }
}
