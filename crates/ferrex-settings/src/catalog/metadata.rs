//! Where titles, artwork and details come from.

section! {
    "metadata", "Metadata", "Where titles, artwork and details come from.";

    TMDB_KEY: Option<String> = "metadata.tmdb_key" {
        "TMDB key",
        "Ferrex asks The Movie Database for titles, artwork and cast. Get a key in your account settings at themoviedb.org. TMDB allows free noncommercial use with attribution. Ask TMDB about a license for commercial use.",
        Kind::Secret { min: 16 },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        older: [OlderName::Same("TMDB_API_KEY")],
    }
    LANGUAGE: Option<String> = "metadata.language" {
        "Language",
        "For titles and descriptions, such as en-US or de-DE. Leave it empty for the provider's own choice.",
        Kind::Text { optional: true },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        older: [OlderName::Same("TMDB_LANG")],
    }
    REGION: Option<String> = "metadata.region" {
        "Region",
        "For release dates and age ratings, as two letters such as US or DE.",
        Kind::Text { optional: true },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        older: [OlderName::Same("TMDB_REGION")],
    }
    TVDB_TOKEN: Option<String> = "metadata.tvdb_token" {
        "TVDB token",
        "Only needed for series that use the episode order of TheTVDB.",
        Kind::Secret { min: 16 },
        Fallback::Text(""),
        applies: Applies::AtOnce,
        level: Level::Advanced,
        older: [OlderName::Same("TVDB_API_TOKEN")],
    }
    ARTWORK_AT_ONCE: usize = "metadata.artwork_at_once" {
        "Artwork downloads at the same time",
        "Fewer spare a slow internet connection during the first scan.",
        Kind::Number { min: 1, max: 64, unit: "downloads", automatic: false },
        Fallback::Number(12),
        level: Level::Advanced,
        older: [OlderName::Same("IMAGE_DOWNLOAD_CONCURRENCY")],
    }
}
