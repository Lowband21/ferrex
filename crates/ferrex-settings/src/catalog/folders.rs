//! Where the server keeps and finds files.

section! {
    "folders", "Folders", "Where Ferrex finds your media and keeps its own files.";

    MEDIA: Option<PathBuf> = "folders.media" {
        "Media folder",
        "The folder that holds your films and series. Libraries use folders inside it.",
        Kind::Path { folder: true, optional: true },
        Fallback::Text(""),
        older: [OlderName::Same("MEDIA_ROOT")],
    }
    MUSIC: Option<PathBuf> = "folders.music" {
        "Music folder",
        "Optional dedicated folder for Music libraries. When set, Music can use this folder or its subfolders. Other library types use the media folder.",
        Kind::Path { folder: true, optional: true },
        Fallback::Text(""),
        level: Level::Advanced,
    }
    CACHE: Option<PathBuf> = "folders.cache" {
        "Cache folder",
        "Artwork and other files that Ferrex can make again. An SSD keeps browsing quick. Leave it empty to keep them in the server's own folder.",
        Kind::Path { folder: true, optional: true },
        Fallback::Text(""),
        older: [OlderName::Same("CACHE_DIR")],
    }
    IMAGES: Option<PathBuf> = "folders.images" {
        "Artwork folder",
        "Posters and backgrounds. Leave it empty to keep them in the cache folder.",
        Kind::Path { folder: true, optional: true },
        Fallback::Text(""),
        level: Level::Advanced,
        older: [OlderName::Same("IMAGE_CACHE_DIR")],
    }
    CONVERTED: Option<PathBuf> = "folders.conversion" {
        "Conversion folder",
        "What the converter remembers about this machine's graphics. Leave it empty to keep it in the cache folder.",
        Kind::Path { folder: true, optional: true },
        Fallback::Text(""),
        level: Level::Advanced,
        older: [OlderName::Same("TRANSCODE_CACHE_DIR")],
    }
}
