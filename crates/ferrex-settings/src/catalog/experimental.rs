//! Operator opt-ins independent of account settings.

section! {
    "experimental", "Experimental", "Features still being tested. Each one stays off until you turn it on.";

    MUSIC: bool = "experimental.music" {
        "Music libraries (Experimental)",
        "Offer Music in Add Library. Music uses normal library permissions and can include videos. Turning this off hides these libraries and stops their scans on restart. Files and listening history are retained.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    MUSIC_COVER_ART_ARCHIVE: bool = "experimental.music_cover_art_archive" {
        "Cover Art Archive for Music",
        "With Music enabled, use an exact MusicBrainz release ID from file tags or a verified album match to request missing front covers. Local pictures and pinned covers take priority.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    MUSIC_BRIDGE: bool = "experimental.music_bridge" {
        "Music Assistant and OpenSubsonic (Experimental)",
        "With Music enabled, allow read-only program keys for individual Music libraries. Use TLS and hide query strings in proxy logs. Each key can be revoked in Connections.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    MUSIC_ROOMS: Option<String> = "experimental.music_rooms" {
        "Music Assistant room access",
        "Optional secret JSON profile for connected speakers. Requires Music and the OpenSubsonic bridge. Grant specific accounts and queues only. A blank profile disables room control.",
        Kind::Secret { min: 16 },
        Fallback::Text(""),
        level: Level::Advanced,
    }
    LISTENBRAINZ: Option<String> = "experimental.listenbrainz" {
        "ListenBrainz accounts",
        "Optional secret JSON of account IDs, ListenBrainz users and tokens. Each listener chooses whether to share future Music listens from a library. Leave blank to disable external delivery.",
        Kind::Secret { min: 16 },
        Fallback::Text(""),
        level: Level::Advanced,
    }
    REVIEW_SOURCES: Option<String> = "experimental.review_sources" {
        "Metadata sources for Review",
        "Optional secret JSON profile for Shoko and individual MusicBrainz file checks. Older TMDB library lists allow manual checks. Set up automatic album or anime matching on each library.",
        Kind::Secret { min: 16 },
        Fallback::Text(""),
        level: Level::Advanced,
    }
    OFFLINE_DAYS: u32 = "experimental.offline_days" {
        "Offline copies of music and anime",
        "How long an authorized device can play downloaded items without reconnecting. Zero disables new downloads and renewals. Expiry still applies on disconnected devices. Requires permission to stream and download.",
        Kind::Number { min: 0, max: 30, unit: "days", automatic: false },
        Fallback::Number(0),
        level: Level::Advanced,
    }
    ANIME: bool = "experimental.anime" {
        "Anime libraries (Experimental)",
        "Offer Anime in Add Library for films and series in one library. Turning this off hides these libraries and stops their scans on restart. Files and viewing history are retained.",
        Kind::Switch,
        Fallback::Switch(false),
    }
    STORY: bool = "experimental.story" {
        "Story (Experimental)",
        "Offers captioned replay and Find my place. Viewers can opt into personal history for reminders, recovery points and saved edits. Turning this off blocks access and recording without deleting their data.",
        Kind::Switch,
        Fallback::Switch(false),
        applies: Applies::AtOnce,
    }
}

#[cfg(test)]
mod tests {
    use crate::{catalog::Applies, settings::Settings};

    use super::{ANIME, MUSIC, MUSIC_BRIDGE, MUSIC_ROOMS, STORY};

    #[test]
    fn library_previews_are_independent_startup_choices() {
        let settings = Settings::default();
        assert!(settings.get(&MUSIC_ROOMS).is_none());
        assert!(settings.get(&super::REVIEW_SOURCES).is_none());
        assert_eq!(settings.get(&super::OFFLINE_DAYS), 0);
        for key in [
            &MUSIC,
            &ANIME,
            &MUSIC_BRIDGE,
            &super::MUSIC_COVER_ART_ARCHIVE,
        ] {
            assert!(!settings.get(key));
            assert_eq!(key.setting().applies, Applies::Restart);
        }
    }

    #[test]
    fn story_requires_an_explicit_server_opt_in() {
        assert!(!Settings::default().get(&STORY));
        let definition = STORY.setting();
        assert!(definition.title.contains("Experimental"));
        assert_eq!(definition.applies, Applies::AtOnce);
    }
}
