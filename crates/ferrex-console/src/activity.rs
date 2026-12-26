//! Who is watching, in words.

use crate::{
    Facts,
    clock::{many, position},
    machine::scaled,
};
use ferrex_api_types::api::{
    routes::v1::images,
    types::playback::{PlaybackActivity, PlaybackCoverage, Watching},
};
use ferrex_model::playback::plan::ReasonKind;
use std::collections::BTreeSet;
use uuid::Uuid;

/// Where people read how to give the server something to convert with, and
/// what to do when it is not used.
pub const HELP: &str = "https://docs.ferrexmedia.org/operator/conversion/";

/// `Nobody is watching` or `3 people are watching`.
pub fn summary(activity: &PlaybackActivity) -> String {
    let people = activity.watching.iter().map(|one| one.user.as_str());
    match people.collect::<BTreeSet<_>>().len() {
        0 => "Nobody is watching".into(),
        1 => "One person is watching".into(),
        many => format!("{many} people are watching"),
    }
}

/// What there is to know about a stream.
pub fn facts(one: &Watching) -> Facts {
    let on = one.device.clone().unwrap_or_else(|| "Unknown".into());
    let speed = one.speed.map(|speed| format!("{speed:.1} times playback"));
    let known = [
        ("Person", Some(one.user.clone())),
        ("Device", Some(on)),
        ("Plays", Some(one.plays.clone())),
        ("Position", place(one)),
        ("Sends", rate(one)),
        ("Converts", speed),
    ];
    let known = known.into_iter();
    known
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
}

/// `No film is being converted` or `3 films are being converted`.
pub fn converting(activity: &PlaybackActivity) -> String {
    match activity.conversions {
        0 => "No film is being converted".into(),
        1 => "One film is being converted".into(),
        films => format!("{films} films are being converted"),
    }
}

/// How many files a device gets in which way, the best first.
pub fn ways(known: &PlaybackCoverage) -> Vec<(&'static str, u32)> {
    let ways = [
        ("As it is", known.original + known.repackaged),
        ("Sound converted", known.audio_converted),
        ("Picture converted", known.video_converted),
        ("Not at all", known.unplayable),
    ];
    ways.into_iter().filter(|(_, files)| *files > 0).collect()
}

/// What keeps files from being sent to a device as they are, and how many.
pub fn hindrances(known: &PlaybackCoverage) -> Vec<(String, u32)> {
    let all = known.reasons.iter().map(|one| {
        let what = reason(one.kind);
        let words = match &one.detail {
            Some(detail) => format!("{what}: {detail}"),
            None => what.to_owned(),
        };
        (words, one.files)
    });
    all.collect()
}

/// Where the wide picture behind a stream is.
pub fn picture(id: Uuid) -> String {
    let path = images::IID_ITEM.replace("{iid}", &id.to_string());
    format!("{path}?wide=true")
}

/// `Anna · Living room`, or just the name on a device without one.
pub fn who(one: &Watching) -> String {
    match &one.device {
        Some(device) => format!("{} · {device}", one.user),
        None => one.user.clone(),
    }
}

/// How far they are, from 0 to 1.
pub fn progress(one: &Watching) -> Option<f32> {
    let (position, duration) = (one.position?, one.duration?);
    (duration > 0.0).then(|| (position / duration).clamp(0.0, 1.0) as f32)
}

/// `0:42:10 of 1:57:00`.
pub fn place(one: &Watching) -> Option<String> {
    let (at, all) = (one.position?, one.duration?);
    Some(format!("{} of {}", position(at), position(all)))
}

/// `38 Mb/s`.
pub fn rate(one: &Watching) -> Option<String> {
    Some(scaled(one.bit_rate? as f64, 1_000.0, "b/s"))
}

/// What all of them take together: `74 Mb/s going out`.
pub fn going_out(activity: &PlaybackActivity) -> Option<String> {
    let rates = activity.watching.iter().filter_map(|one| one.bit_rate);
    let all: u64 = rates.sum();
    (all > 0)
        .then(|| format!("{} going out", scaled(all as f64, 1_000.0, "b/s")))
}

/// The sign of a device in the Lucide set.
pub fn sign(name: Option<&str>, platform: Option<&str>) -> &'static str {
    let platform = platform.unwrap_or_default().to_lowercase();
    let name = name.unwrap_or_default().to_lowercase();
    // A television signs in as any other Android device.
    if platform.contains("tv") || name.contains("tv") {
        "tv"
    } else if name.contains("ipad") || name.contains("tablet") {
        "tablet"
    } else if platform.contains("android") || platform.contains("ios") {
        "smartphone"
    } else {
        "monitor"
    }
}

/// What keeps a file from being played as it is, in a word or two.
pub fn reason(kind: ReasonKind) -> &'static str {
    match kind {
        ReasonKind::Container => "Kind of file",
        ReasonKind::VideoCodec | ReasonKind::VideoProfile => "Video format",
        ReasonKind::VideoSize => "Picture size",
        ReasonKind::FrameRate => "Frame rate",
        ReasonKind::BitDepth | ReasonKind::Chroma => "Colour depth",
        ReasonKind::BitRate => "Bit rate",
        ReasonKind::Hdr | ReasonKind::KeepsHdr => "HDR",
        ReasonKind::Interlaced => "Interlaced video",
        ReasonKind::AudioCodec => "Sound format",
        ReasonKind::AudioChannels => "Sound channels",
        ReasonKind::Subtitles => "Subtitles",
        ReasonKind::Connection | ReasonKind::DataLimit => "Connection",
        ReasonKind::Quality => "Chosen quality",
        ReasonKind::Failed => "Failed before",
        ReasonKind::ServerSpeed
        | ReasonKind::ServerBusy
        | ReasonKind::ServerOff => "This server",
        ReasonKind::Unknown => "Something else",
    }
}

/// How many more films the machine can convert at the same time.
pub fn room(activity: &PlaybackActivity) -> String {
    if !activity.limits.convert {
        return "Conversion is off. Films play only where they fit.".into();
    }
    if activity.testing {
        return "Trying what this machine can do".into();
    }
    match activity.room.saturating_sub(activity.conversions) {
        0 if activity.conversions == 0 => {
            "This machine is too slow to convert films".into()
        }
        0 => "No room for another film".into(),
        room => {
            format!("Room for about {}", many(room.into(), "film", "films"))
        }
    }
}

/// The converter that films are converted with first.
pub fn converter(activity: &PlaybackActivity) -> Option<&str> {
    let works = activity.converters.iter().find(|one| one.works);
    works.map(|one| one.name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_api_types::api::types::playback::ConversionLimits;

    fn watching() -> Watching {
        Watching {
            key: None,
            media: None,
            backdrop: None,
            user: "Anna".into(),
            device: Some("Living room".into()),
            platform: Some("android-tv".into()),
            title: "Arrival".into(),
            position: Some(2_530.0),
            duration: Some(7_020.0),
            plays: "Original".into(),
            converted: false,
            why: None,
            speed: None,
            bit_rate: Some(38_000_000),
        }
    }

    fn activity(conversions: u32, room: u32) -> PlaybackActivity {
        PlaybackActivity {
            watching: vec![watching(), watching()],
            conversions,
            room,
            converters: Vec::new(),
            testing: false,
            limits: ConversionLimits::default(),
        }
    }

    #[test]
    fn a_stream_is_said_in_a_few_words() {
        let one = watching();
        assert_eq!(who(&one), "Anna · Living room");
        assert_eq!(place(&one).unwrap(), "0:42:10 of 1:57:00");
        assert_eq!(rate(&one).unwrap(), "38 Mb/s");
        assert_eq!(sign(None, one.platform.as_deref()), "tv");
        assert_eq!(sign(Some("Bravia TV"), Some("android")), "tv");
        assert_eq!(sign(Some("Pixel 9"), Some("android")), "smartphone");
        assert_eq!(going_out(&activity(0, 0)).unwrap(), "76 Mb/s going out");
    }

    #[test]
    fn one_person_with_two_screens_is_one_person() {
        let mut now = activity(0, 0);
        assert_eq!(summary(&now), "One person is watching");
        now.watching[1].user = "Ben".into();
        assert_eq!(summary(&now), "2 people are watching");
        let known = facts(&now.watching[1]);
        assert_eq!(known[0], ("Person", "Ben".to_owned()));
        assert!(known.iter().all(|(name, _)| *name != "Converts"));
    }

    #[test]
    fn the_room_for_films_is_what_is_left() {
        assert_eq!(room(&activity(1, 4)), "Room for about 3 films");
        assert_eq!(room(&activity(3, 4)), "Room for about 1 film");
        assert_eq!(room(&activity(4, 4)), "No room for another film");
        assert!(room(&activity(0, 0)).contains("too slow"));
    }
}
