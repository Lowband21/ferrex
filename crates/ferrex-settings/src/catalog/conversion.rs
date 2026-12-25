//! Changing films for devices that cannot play the original.

section! {
    "conversion", "Conversion", "When a device or connection cannot take the original, the server changes as little of it as it can.";

    CONVERT: bool = "conversion.enabled" {
        "Convert films",
        "Off: every app plays only what it can play as it is.",
        Kind::Switch,
        Fallback::Switch(true),
        applies: Applies::AtOnce,
    }
    AT_ONCE: Option<u32> = "conversion.at_once" {
        "At the same time",
        "Automatic goes by what this machine managed when it was tested.",
        Kind::Number { min: 1, max: 64, unit: "films", automatic: true },
        Fallback::Text(crate::AUTOMATIC),
        applies: Applies::AtOnce,
    }
    LARGEST: String = "conversion.largest" {
        "Largest picture",
        "For converted films only. Originals always keep their size.",
        Kind::Choice { of: &[
            Choice { value: "2160p", title: "4K" },
            Choice { value: "1080p", title: "1080p" },
            Choice { value: "720p", title: "720p" },
            Choice { value: "480p", title: "480p" },
        ] },
        Fallback::Text("2160p"),
        applies: Applies::AtOnce,
    }
    FFMPEG: String = "conversion.ffmpeg" {
        "FFmpeg program",
        "The Ferrex packages bring their own. Set this to use another one.",
        Kind::Text { optional: false },
        Fallback::Text("ffmpeg"),
        level: Level::Advanced,
        place: Place::Machine,
        older: [OlderName::Same("FFMPEG_PATH")],
    }
    FFPROBE: String = "conversion.ffprobe" {
        "FFprobe program",
        "Belongs to FFmpeg and reads what is in a file.",
        Kind::Text { optional: false },
        Fallback::Text("ffprobe"),
        level: Level::Advanced,
        place: Place::Machine,
        older: [OlderName::Same("FFPROBE_PATH")],
    }
}
