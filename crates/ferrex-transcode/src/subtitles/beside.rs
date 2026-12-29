//! Subtitle files that people keep beside their films.

use super::pictures::{BLU_RAY, DVD};
use crate::language;
use encoding_rs::Encoding;
use ferrex_model::playback::facts::{Label, SubtitleForm};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// A subtitle file that belongs to a film.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beside {
    /// Its way from the folder of the film, with `/` between the parts.
    pub name: String,
    pub path: PathBuf,
    /// Which of the subtitles in it these are, as FFmpeg counts.
    pub stream: u32,
    /// As FFmpeg calls it.
    pub codec: String,
    pub form: SubtitleForm,
    pub label: Label,
}

/// Far more than any film has.
const MOST: usize = 200;
/// A whole series as text is smaller than this.
const LARGEST: u64 = 16 << 20;

const VIDEOS: &[&str] = &[
    "mkv", "mp4", "m4v", "mov", "avi", "webm", "wmv", "ts", "m2ts", "mts",
    "mpg", "mpeg", "vob", "flv", "ogm", "ogv", "divx", "asf", "3gp",
];
/// The last word in the names of videos that come with a film.
const EXTRAS: &[&str] = &["trailer", "sample", "featurette"];
/// Folders for the subtitles of the films beside them.
const FOLDERS: &[&str] = &["subs", "sub", "subtitles", "subtitle"];

/// Every subtitle file of `film`, the ones closest to it first.
pub fn find(film: &Path) -> Vec<Beside> {
    let (Some(folder), Some(stem)) = (film.parent(), stem(film)) else {
        return Vec::new();
    };
    let entries = list(folder);
    let has = |one: &Entry, kinds: &[&str]| {
        let kind = one.name.rsplit_once('.').map_or("", |(_, kind)| kind);
        kinds.iter().any(|known| known.eq_ignore_ascii_case(kind))
    };
    let extra = |one: &&Entry| {
        let name = one.name.rsplit_once('.').map_or("", |(own, _)| own);
        let last = name.rsplit(BREAKS).next().unwrap_or_default();
        EXTRAS.iter().any(|known| known.eq_ignore_ascii_case(last))
    };
    let videos = entries.iter().filter(|one| has(one, VIDEOS) && !extra(one));
    let videos = videos.map(|one| episode(&one.name)).collect::<Vec<_>>();
    let number = episode(&stem);
    let only = videos.iter().filter(|one| **one == number).count() == 1;
    // The only film of a folder needs no names to tell what belongs to it.
    // For an episode its number will do: people rename their shows, and not
    // always the subtitles.
    let named = |own: &str| {
        videos.len() == 1 || only && number.is_some() && episode(own) == number
    };
    let mut found = Vec::new();
    let mut add = |entries: &[Entry], way: &str, all: bool| {
        for entry in entries.iter().filter(|one| !one.folder) {
            let all = all || named(&entry.name);
            match belonging(entry, way, &stem, all) {
                Some(one) if one.codec == DVD => found.extend(dvd(one)),
                one => found.extend(one),
            }
        }
    };
    add(&entries, "", false);
    for entry in entries.iter().filter(|one| one.folder) {
        if !FOLDERS
            .iter()
            .any(|one| one.eq_ignore_ascii_case(&entry.name))
        {
            continue;
        }
        let way = format!("{}/", entry.name);
        let inside = list(&entry.path);
        add(&inside, &way, false);
        // One folder for each episode.
        for episode in inside.iter().filter(|one| one.folder) {
            if episode.name.eq_ignore_ascii_case(&stem) {
                let way = format!("{way}{}/", episode.name);
                add(&list(&episode.path), &way, true);
            }
        }
    }
    found.truncate(MOST);
    found
}

struct Entry {
    name: String,
    path: PathBuf,
    folder: bool,
}

/// What a folder holds, by name. Nothing when it cannot be read.
fn list(folder: &Path) -> Vec<Entry> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let entries = entries.take(20_000).filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let path = entry.path();
        let kind = entry.file_type().ok()?;
        let folder = kind.is_dir() || kind.is_symlink() && path.is_dir();
        (!name.starts_with('.')).then_some(Entry { name, path, folder })
    });
    let mut entries = entries.collect::<Vec<_>>();
    entries.sort_unstable_by(|one, other| one.name.cmp(&other.name));
    entries
}

fn stem(path: &Path) -> Option<String> {
    Some(path.file_stem()?.to_str()?.to_owned())
}

/// Season and episode, for a name with something like `S01E02` in it.
fn episode(name: &str) -> Option<(u32, u32)> {
    let name = name.to_ascii_lowercase();
    let number = |text: &str| {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        Some((text[..digits].parse().ok()?, text[digits..].to_owned()))
    };
    name.match_indices('s').find_map(|(at, _)| {
        let (season, rest) = number(&name[at + 1..])?;
        let rest = rest.trim_start_matches(BREAKS).strip_prefix('e')?;
        Some((season, number(rest)?.0))
    })
}

/// `entry` as a subtitle file of the film called `film`. With `all`, its own
/// name need not say that it belongs to it.
fn belonging(
    entry: &Entry,
    way: &str,
    film: &str,
    all: bool,
) -> Option<Beside> {
    let (own, kind) = entry.name.rsplit_once('.')?;
    let (codec, form) = match kind.to_ascii_lowercase().as_str() {
        "srt" => ("subrip", SubtitleForm::Text),
        "vtt" | "webvtt" => ("webvtt", SubtitleForm::Text),
        "ass" => ("ass", SubtitleForm::Text),
        "ssa" => ("ssa", SubtitleForm::Text),
        "sup" => (BLU_RAY, SubtitleForm::Image),
        "idx" => (DVD, SubtitleForm::Image),
        _ => return None,
    };
    let after = own
        .get(..film.len())
        .filter(|start| start.eq_ignore_ascii_case(film))
        .map(|_| &own[film.len()..])
        .filter(|rest| rest.is_empty() || rest.starts_with(BREAKS));
    let label = match after {
        Some(rest) => label(rest, true),
        // What else is in this name may be anything.
        None if all => label(own, false),
        None => return None,
    };
    Some(Beside {
        name: format!("{way}{}", entry.name),
        path: entry.path.clone(),
        stream: 0,
        codec: codec.to_owned(),
        form,
        label,
    })
}

/// Each language of the subtitles of a DVD, which share an index of times.
/// Their pictures are in a second file.
fn dvd(index: Beside) -> Vec<Beside> {
    let loud = index.path.extension().is_some_and(|kind| kind == "IDX");
    let pictures = index.path.with_extension(if loud { "SUB" } else { "sub" });
    if !pictures.is_file() {
        return Vec::new();
    }
    let lines = fs::read(&index.path).unwrap_or_default();
    let lines = String::from_utf8_lossy(&lines);
    let mut found = Vec::<Beside>::new();
    let mut next = None;
    for line in lines.lines() {
        let Some((name, value)) = line.trim().split_once(':') else {
            continue;
        };
        match (name, &mut next) {
            ("id", _) => {
                let mut label = index.label.clone();
                let id = value.split(',').next().unwrap_or_default();
                if let Some(code) = language::code(id.trim()) {
                    label.language = Some(code.to_owned());
                }
                next = Some(label);
            }
            ("alt", Some(label)) => {
                label.title = Some(value.trim().to_owned());
            }
            // FFmpeg does not count a language without any pictures.
            ("timestamp", _) => found.extend(next.take().map(|label| {
                let stream = found.len() as u32;
                let mut name = index.name.clone();
                if stream > 0 {
                    name += &format!("#{stream}");
                }
                Beside {
                    name,
                    stream,
                    label,
                    ..index.clone()
                }
            })),
            _ => {}
        }
    }
    found
}

const BREAKS: [char; 8] = ['.', '-', '_', ' ', '[', ']', '(', ')'];

/// What the words of a file's name say about it. Unless they are its `own`,
/// they may be the title of the film, and only the last one says something.
pub(super) fn label(name: &str, own: bool) -> Label {
    let words = name.split(BREAKS).filter(|word| !word.is_empty());
    let mut label = Label::default();
    let mut rest = Vec::new();
    // Both a language and the hearing impaired.
    let mut hi = false;
    for word in words {
        match word.to_ascii_lowercase().as_str() {
            "forced" | "foreign" => label.forced = true,
            "default" => label.default = true,
            "sdh" | "cc" => label.hearing_impaired = true,
            "commentary" => label.commentary = true,
            "hi" => hi = true,
            _ => rest.push(word),
        }
    }
    let known = |word: &&str| language::code(word).is_some();
    let place = if own {
        rest.iter().position(known)
    } else {
        let last = rest.len().checked_sub(1);
        last.filter(|n| known(&rest[*n]))
    };
    if let Some(n) = place {
        let word = rest.remove(n);
        let region = rest.get(n).and_then(|word| region_of(word));
        label.language = match region {
            Some(region) => {
                rest.remove(n);
                Some(format!("{}-{region}", word.to_ascii_lowercase()))
            }
            None => language::code(word).map(String::from),
        };
        label.hearing_impaired |= hi;
    } else if hi {
        label.language = language::code("hi").map(String::from);
    }
    rest.retain(|word| !word.bytes().all(|one| one.is_ascii_digit()));
    if own && !rest.is_empty() {
        label.title = Some(rest.join(" "));
    }
    label
}

/// Where a kind of a language is spoken or how it is written.
fn region_of(word: &str) -> Option<&'static str> {
    const REGIONS: [&str; 14] = [
        "BR", "PT", "US", "GB", "CA", "AU", "MX", "419", "ES", "CN", "TW",
        "HK", "Hans", "Hant",
    ];
    REGIONS
        .into_iter()
        .find(|one| one.eq_ignore_ascii_case(word))
}

/// The words of a subtitle file. Old ones do not say how they are encoded,
/// which their language tells most of the time.
pub(super) fn read(path: &Path, language: Option<&str>) -> io::Result<String> {
    if fs::metadata(path)?.len() > LARGEST {
        return Err(io::Error::other("too large for a subtitle file"));
    }
    let bytes = fs::read(path)?;
    Ok(decode(bytes, language))
}

pub(super) fn decode(bytes: Vec<u8>, language: Option<&str>) -> String {
    if let Some(text) = super::markup::decode_marked(&bytes) {
        return text;
    }
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            let encoding = usual_encoding(language);
            encoding.decode(error.as_bytes()).0.into_owned()
        }
    }
}

/// How text in a language was written before Unicode.
fn usual_encoding(language: Option<&str>) -> &'static Encoding {
    use encoding_rs::*;
    let language = language.and_then(language::tag).unwrap_or_default();
    let traditional = ["TW", "HK", "Hant"];
    match language.split('-').next().unwrap_or_default() {
        "zh" if traditional.iter().any(|one| language.ends_with(one)) => BIG5,
        "zh" => GB18030,
        "ja" => SHIFT_JIS,
        "ko" => EUC_KR,
        "ru" | "uk" | "be" | "bg" | "mk" | "sr" => WINDOWS_1251,
        "pl" | "cs" | "sk" | "hu" | "sl" | "hr" | "bs" | "ro" | "sq" => {
            WINDOWS_1250
        }
        "el" => WINDOWS_1253,
        "tr" | "az" => WINDOWS_1254,
        "he" => WINDOWS_1255,
        "ar" | "fa" | "ur" => WINDOWS_1256,
        "lt" | "lv" | "et" => WINDOWS_1257,
        "vi" => WINDOWS_1258,
        "th" => WINDOWS_874,
        _ => WINDOWS_1252,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path, film: &str) -> Vec<(String, Label)> {
        let found = find(&folder.join(film)).into_iter();
        found.map(|one| (one.name, one.label)).collect()
    }

    fn make(folder: &Path, files: &[&str]) {
        for file in files {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
    }

    fn language(code: &str) -> Label {
        Label {
            language: Some(code.into()),
            ..Label::default()
        }
    }

    #[test]
    fn an_episode_only_gets_its_own_files() {
        let folder = tempfile::tempdir().unwrap();
        make(
            folder.path(),
            &[
                "Show.S01E01.mkv",
                "Show.S01E01.srt",
                "Show.S01E01.en.forced.srt",
                "Show.S01E01.pt-BR.Signs & Songs.ASS",
                "Show.S01E01.hi.srt",
                "Show.S01E01.eng.hi.srt",
                "Show.S01E01.nfo",
                "Show.S01E010.srt",
                "Show.S01E02.mkv",
                "Show.S01E02.srt",
                "Subs/Show.S01E01.de.vtt",
                "Subs/Show.S01E02.de.vtt",
                "Subs/Show.S01E01/2_English.srt",
                "Subs/Show.S01E02/2_English.srt",
                "Extras/Show.S01E01.fr.srt",
            ],
        );
        let forced = Label {
            forced: true,
            ..language("eng")
        };
        let signs = Label {
            title: Some("Signs & Songs".into()),
            ..language("pt-BR")
        };
        let hearing = Label {
            hearing_impaired: true,
            ..language("eng")
        };
        let expected = [
            ("Show.S01E01.en.forced.srt", forced),
            ("Show.S01E01.eng.hi.srt", hearing),
            ("Show.S01E01.hi.srt", language("hin")),
            ("Show.S01E01.pt-BR.Signs & Songs.ASS", signs),
            ("Show.S01E01.srt", Label::default()),
            ("Subs/Show.S01E01.de.vtt", language("ger")),
            ("Subs/Show.S01E01/2_English.srt", language("eng")),
        ];
        let expected = expected.map(|(name, label)| (name.to_owned(), label));
        assert_eq!(names(folder.path(), "Show.S01E01.mkv"), expected);
    }

    #[test]
    fn a_renamed_episode_keeps_its_subtitles() {
        let folder = tempfile::tempdir().unwrap();
        make(
            folder.path(),
            &[
                "Show - S01E02 - Title.mkv",
                "Show - S01E03 - Title.mkv",
                "Another - S01E03.mkv",
                "SHOW.s1e02.1080p-GROUP.en.srt",
                "Show.S01E03.1080p-GROUP.srt",
                "Show.S01E12.1080p-GROUP.srt",
                "Subs/show.S01.E02.fr.srt",
            ],
        );
        let found = |film: &str| {
            let found = names(folder.path(), film).into_iter();
            found.map(|(name, _)| name).collect::<Vec<_>>()
        };
        assert_eq!(
            found("Show - S01E02 - Title.mkv"),
            ["SHOW.s1e02.1080p-GROUP.en.srt", "Subs/show.S01.E02.fr.srt"]
        );
        // It may belong to either of them.
        assert!(found("Show - S01E03 - Title.mkv").is_empty());
    }

    #[test]
    fn the_only_film_of_a_folder_gets_every_file_in_it() {
        let folder = tempfile::tempdir().unwrap();
        make(
            folder.path(),
            &[
                "A.French.Film.2010.1080p.mkv",
                "A.French.Film-trailer.mp4",
                "A.French.Film.2010.srt",
                "Subs/French SDH.srt",
                "Trailers/French.srt",
            ],
        );
        let french = Label {
            hearing_impaired: true,
            ..language("fre")
        };
        assert_eq!(
            names(folder.path(), "A.French.Film.2010.1080p.mkv"),
            [
                ("A.French.Film.2010.srt".to_owned(), Label::default()),
                ("Subs/French SDH.srt".to_owned(), french),
            ]
        );
        assert_eq!(find(&folder.path().join("gone/Film.mkv")), []);
    }

    #[test]
    fn subtitles_from_discs_are_found_too() {
        let folder = tempfile::tempdir().unwrap();
        make(
            folder.path(),
            &["Film.mkv", "Film.en.sup", "Film.sub", "Film.de.idx"],
        );
        let (index, _) = super::super::made::dvd(&[(1000, 2000)]);
        let index = index.replace("id: en", "alt: Commentary\nid: --");
        let index = index.replace("index: 2\n", "index: 2\nalt: Signs\n");
        fs::write(folder.path().join("Film.idx"), &index).unwrap();
        fs::write(folder.path().join("Film.de.idx"), &index).unwrap();
        let found = find(&folder.path().join("Film.mkv")).into_iter();
        let found =
            found.map(|one| (one.name, one.codec, one.stream, one.label));
        let signs = Label {
            title: Some("Signs".into()),
            ..language("ger")
        };
        assert_eq!(
            found.collect::<Vec<_>>(),
            [
                ("Film.en.sup".into(), BLU_RAY.into(), 0, language("eng")),
                ("Film.idx".into(), DVD.into(), 0, Label::default()),
                ("Film.idx#1".into(), DVD.into(), 1, signs),
            ],
            "the pictures of Film.de.idx are missing"
        );
    }

    #[test]
    fn old_files_are_read_in_the_encoding_of_their_language() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("old.srt");
        for (bytes, language, expected) in [
            (&b"caf\xe9"[..], None, "café"),
            (b"\xcf\xf0\xe8\xe2\xe5\xf2", Some("rus"), "Привет"),
            (b"\x82\xa0", Some("jpn"), "あ"),
            (b"\xff\xfeh\0i\0", Some("rus"), "hi"),
            ("žluť".as_bytes(), Some("cze"), "žluť"),
        ] {
            fs::write(&path, bytes).unwrap();
            assert_eq!(read(&path, language).unwrap(), expected);
        }
    }
}
