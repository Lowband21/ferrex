//! Language and subtitle intent survives provider and stream ID changes.
//! Track IDs are used only within a single native-engine snapshot.
use super::track_selection::{
    AudioTrackRole, normalize_language_tag, resolve_audio_track_role,
};

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DialogueTrack {
    pub id: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub preferred: bool,
    pub forced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DialogueSelection {
    pub audio: Option<String>,
    pub subtitle: Option<String>,
    pub missing_audio: bool,
    pub missing_dialogue: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DialogueChoice {
    pub code: Option<String>,
    pub label: String,
}

fn base(tag: &str) -> Option<String> {
    normalize_language_tag(tag)?
        .split('-')
        .next()
        .map(str::to_owned)
}

fn language(tag: &str) -> String {
    match tag {
        "en" => "English".into(),
        "ja" => "Japanese".into(),
        "ko" => "Korean".into(),
        "zh" => "Chinese".into(),
        "es" => "Spanish".into(),
        "de" => "German".into(),
        "fr" => "French".into(),
        "pt" => "Portuguese".into(),
        "it" => "Italian".into(),
        _ => tag.to_ascii_uppercase(),
    }
}

/// Include the common choices even on series pages with no probed tracks.
pub fn choices(
    audio: &[String],
    subtitles: &[String],
    saved: Option<&str>,
) -> Vec<DialogueChoice> {
    let mut result = vec![DialogueChoice {
        code: None,
        label: "Automatic".into(),
    }];
    let mut offer = |a: &str, s: &str| {
        let code = Some(format!("{a}/{s}"));
        if result.iter().any(|choice| choice.code == code) {
            return;
        }
        let label = if a == s {
            format!("{} + signs and songs", language(a))
        } else {
            format!("{} + {} subtitles", language(a), language(s))
        };
        result.push(DialogueChoice { code, label });
    };
    offer("ja", "en");
    offer("en", "en");
    if let Some((a, s)) = saved.and_then(|c| c.split_once('/')) {
        offer(a, s);
    }
    for s in subtitles.iter().filter_map(|t| base(t)).take(8) {
        offer("ja", &s);
        if audio.iter().any(|t| base(t).as_ref() == Some(&s)) {
            offer(&s, &s);
        }
    }
    for a in audio.iter().filter_map(|t| base(t)).take(8) {
        offer(&a, "en");
    }
    result
}

fn signs_only(track: &DialogueTrack) -> bool {
    let label = track
        .title
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let words: Vec<_> = label.split(|c: char| !c.is_alphanumeric()).collect();
    if words
        .iter()
        .any(|w| matches!(*w, "dialogue" | "full" | "complete"))
    {
        return false;
    }
    track.forced
        || words.iter().any(|w| {
            matches!(*w, "signs" | "songs" | "forced" | "lyrics" | "看板")
        })
}

/// Hosts pass playable tracks only and remove commentary and descriptive
/// audio identified by container flags. Do not substitute a partial subtitle
/// for dialogue when the requested dub is unavailable.
pub fn select(
    code: &str,
    audio: &[DialogueTrack],
    subtitles: &[DialogueTrack],
) -> Option<DialogueSelection> {
    let (wanted, reading) = code.split_once('/')?;
    let wanted = base(wanted)?;
    let reading = base(reading)?;
    let picked = audio
        .iter()
        .take(1024)
        .filter(|t| {
            matches!(
                resolve_audio_track_role(
                    AudioTrackRole::Unknown,
                    t.title.as_deref(),
                ),
                AudioTrackRole::Main | AudioTrackRole::Unknown
            )
        })
        .min_by_key(|t| {
            let actual = t.language.as_deref().and_then(base);
            (
                actual.as_ref() != Some(&wanted),
                actual.as_deref() != Some("ja"),
                !t.preferred,
            )
        });
    let actual = picked.and_then(|t| t.language.as_deref()).and_then(base);
    let dubbed = actual.as_ref() == Some(&reading);
    let text = subtitles
        .iter()
        .take(1024)
        .filter(|t| {
            t.language.as_deref().and_then(base).as_ref() == Some(&reading)
        })
        .filter(|t| signs_only(t) == dubbed)
        .min_by_key(|t| (!t.preferred, !t.forced));
    Some(DialogueSelection {
        audio: picked.map(|t| t.id.clone()),
        subtitle: text.map(|t| t.id.clone()),
        missing_audio: actual.as_ref() != Some(&wanted),
        missing_dialogue: !dubbed && text.is_none(),
    })
}

/// Play and Up Next must use the same fallback if a sidecar disappears.
pub fn primary_order(
    available: &[String],
    preference: Option<&str>,
) -> Option<&'static str> {
    let orders = [
        "album",
        "story",
        "episode",
        "absolute",
        "broadcast",
        "disc",
        "release",
        "chronological",
        "songs",
        "videos",
        "music_videos",
    ];
    let offered = |name: &&str| available.iter().any(|o| o == *name);
    orders
        .into_iter()
        .filter(offered)
        .find(|o| Some(*o) == preference)
        .or_else(|| orders.into_iter().find(offered))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(id: &str, language: &str, name: &str) -> DialogueTrack {
        DialogueTrack {
            id: id.into(),
            language: Some(language.into()),
            title: Some(name.into()),
            preferred: false,
            forced: false,
        }
    }

    #[test]
    fn catalog_series_prefers_the_viewers_available_order() {
        let orders = vec!["season".into(), "absolute".into(), "story".into()];
        assert_eq!(primary_order(&orders, Some("absolute")), Some("absolute"));
        assert_eq!(primary_order(&orders, Some("disc")), Some("story"));
        assert_eq!(primary_order(&["season".into()], None), None);
    }

    #[test]
    fn catalog_dialogue_falls_back_to_full_when_dub_missing() {
        let original = track("original", "jpn", "Main");
        let dub = track("dub", "en-US", "Main");
        let commentary = track("director", "eng", "Commentary");
        let description = track("ad", "en", "Audio Description");
        let text = [
            track("partial", "en", "Signs & Songs"),
            track("complete", "eng", "Full (including signs)"),
        ];
        let picked = select(
            "en/en",
            &[original.clone(), commentary, description],
            &text,
        )
        .unwrap();
        assert!(picked.missing_audio);
        assert_eq!(picked.audio.as_deref(), Some("original"));
        assert_eq!(picked.subtitle.as_deref(), Some("complete"));
        let both = [original, dub];
        let picked = select("en/en", &both, &text).unwrap();
        assert_eq!(picked.audio.as_deref(), Some("dub"));
        assert_eq!(picked.subtitle.as_deref(), Some("partial"));
        let picked = select("ja/en", &both, &text[..1]).unwrap();
        assert!(picked.missing_dialogue && picked.subtitle.is_none());
        assert_eq!(picked.audio.as_deref(), Some("original"));
        assert_eq!(choices(&["jpn".into()], &["eng".into()], None).len(), 3);
    }
}
