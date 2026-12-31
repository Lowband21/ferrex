//! Reads the names that providers give to films and series.
//!
//! They hold more than the title: `EN - Heat (1995) [4K HDR]`. What stands
//! around the title is taken off, and kept where it says something about the
//! file.

use crate::edition::Cut;
use regex::Regex;
use std::sync::LazyLock;

/// What a name says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Name {
    /// The title alone.
    pub title: String,
    /// A year in brackets.
    pub year: Option<u16>,
    /// Language of the sound, as two or three small letters.
    pub language: Option<String>,
    /// A cut that the name mentions.
    pub cut: Option<Cut>,
    /// Height of the picture that the name promises.
    pub height: Option<u32>,
    /// The name promises HDR.
    pub hdr: bool,
}

/// Compiled once. A pattern here is a constant, and a test uses each of them.
fn pattern(words: &str) -> Regex {
    Regex::new(words).expect("a pattern of this file")
}

/// `EN - `, `|EN| `, `[4K] `, `EN|4K: ` in front of the title.
static FRONT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^[\s|\[(]*(?P<tags>[A-Z0-9+]{2,8}(?:[\s/|+-][A-Z0-9+]{2,8})*)\s*(?:[|\])]+[\s:-]*|\s+[-\u{2013}]\s+|:\s+|-\s+)",
    )
});
/// `(1995)` or `[1995]`.
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[(\[]\s*((?:18|19|20)\d{2})\s*[)\]]"));
/// Something in brackets at the end.
static LAST_BRACKET: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\s*[\[(]([^\[\]()]*)[\])]\s*$"));
/// The last word.
static LAST_WORD: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[\s|._-]+([^\s|._-]+)\s*$"));
/// ` The Final Cut` at the end of a title that has more to it.
static LAST_CUT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?P<title>.*?\w.*?)[\s:,\u{2013}-]+(?P<cut>(?:the\s+)?(?:director['\u{2019}]?s\s+(?:cut|edition)|final\s+cut|extended\s+(?:cut|edition|version)|theatrical\s+(?:cut|version)|special\s+edition|unrated(?:\s+(?:cut|edition|version))?))$",
    )
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| pattern(r"\s+"));

/// Words about the file. None of them is a language.
const FILE_WORDS: &[&str] = &[
    "4k",
    "8k",
    "uhd",
    "fhd",
    "hd",
    "sd",
    "2160p",
    "1440p",
    "1080p",
    "1080i",
    "720p",
    "576p",
    "480p",
    "hdr",
    "hdr10",
    "hdr10+",
    "dv",
    "hevc",
    "avc",
    "h264",
    "h265",
    "x264",
    "x265",
    "av1",
    "10bit",
    "web",
    "webdl",
    "webrip",
    "bluray",
    "bdrip",
    "brrip",
    "dvdrip",
    "hdrip",
    "remux",
    "aac",
    "ac3",
    "eac3",
    "dts",
    "atmos",
    "ddp",
    "ddp5",
    "5.1",
    "7.1",
    "3d",
    "remastered",
    "imax",
    "vip",
    "top",
    "new",
];
/// Words about language that name none.
const LANGUAGE_WORDS: &[&str] = &[
    "multi",
    "dual",
    "sub",
    "subs",
    "subbed",
    "dub",
    "dubbed",
    "dubs",
    "vost",
    "vostfr",
    "vo",
    "vf",
    "vff",
    "vfq",
    "truefrench",
    "latino",
    "lat",
];
/// Languages, and the countries that providers put in their place.
const LANGUAGES: &[&str] = &[
    "af", "al", "ar", "bg", "bn", "br", "cn", "cz", "da", "de", "dk", "el",
    "en", "eng", "es", "esp", "ex", "fa", "fi", "fil", "fr", "ger", "gr", "he",
    "hi", "hr", "hu", "id", "in", "ir", "is", "it", "ita", "ja", "jp", "ko",
    "kr", "ku", "ml", "ms", "mx", "nl", "no", "pb", "pk", "pl", "pt", "ro",
    "rs", "ru", "se", "sk", "sl", "so", "sq", "sr", "sv", "sw", "ta", "te",
    "th", "tl", "tr", "ua", "uk", "ur", "us", "vi", "vn", "zh",
];

/// One word for each language, whichever a provider or a person writes for it.
/// Some providers write a country.
pub fn language(word: &str) -> &str {
    match word {
        "ara" => "ar",
        "ces" | "cze" | "cz" => "cs",
        "chi" | "zho" | "cn" => "zh",
        "dan" | "dk" => "da",
        "deu" | "ger" => "de",
        "dut" | "nld" => "nl",
        "ell" | "gre" | "gr" => "el",
        "eng" | "uk" | "us" => "en",
        "esp" | "mx" | "spa" => "es",
        "fas" | "per" | "ir" => "fa",
        "fin" => "fi",
        "fra" | "fre" => "fr",
        "ita" => "it",
        "jpn" | "jp" => "ja",
        "kor" | "kr" => "ko",
        "nor" => "no",
        "pol" => "pl",
        "br" | "pb" | "por" => "pt",
        "rus" => "ru",
        "rs" | "srp" => "sr",
        "se" | "swe" => "sv",
        "al" | "sqi" => "sq",
        "tur" => "tr",
        "ukr" => "ua",
        "vie" | "vn" => "vi",
        word => word,
    }
}

fn is_file_word(word: &str) -> bool {
    FILE_WORDS.contains(&word)
}

fn is_language(word: &str) -> bool {
    LANGUAGES.contains(&word)
}

/// Whether nothing in `words` belongs to a title.
fn are_tags(words: &str) -> bool {
    let mut any = false;
    let all = split(words).all(|word| {
        any = true;
        let word = word.to_lowercase();
        is_file_word(&word)
            || is_language(&word)
            || LANGUAGE_WORDS.contains(&word.as_str())
    });
    all && any
}

fn split(words: &str) -> impl Iterator<Item = &str> {
    let gap = |one: char| one.is_whitespace() || "/|,_-+[]()".contains(one);
    words.split(gap).filter(|word| !word.is_empty())
}

impl Name {
    /// Takes a provider's name apart.
    pub fn read(name: &str) -> Self {
        let tidy = |text: &str| SPACES.replace_all(text, " ").trim().to_owned();
        let mut rest = tidy(name);
        let mut tags = String::new();
        // `|EN| [4K] ` is two of them.
        for _ in 0..3 {
            let Some(front) = FRONT.captures(&rest) else {
                break;
            };
            let found = &front["tags"];
            let after = &rest[front[0].len()..];
            if !are_tags(found) || after.trim().is_empty() {
                break;
            }
            tags.push(' ');
            tags.push_str(found);
            rest = after.trim().to_owned();
        }
        let mut year = None;
        // A film called `2012 (2009)` has the later one.
        if let Some(found) = YEAR.captures_iter(&rest).last()
            && let Some(whole) = found.get(0)
            && whole.start() > 0
        {
            year = found[1].parse().ok();
            tags.push(' ');
            tags.push_str(&rest[whole.end()..]);
            rest.truncate(whole.start());
            rest.truncate(rest.trim_end().len());
        }
        // Without a year, what is left at the end has to look like a tag.
        while let Some(found) = LAST_BRACKET.captures(&rest) {
            if !are_tags(&found[1]) && Cut::named_in(&found[1]).is_none() {
                break;
            }
            tags.push(' ');
            tags.push_str(&found[1]);
            let length = rest.len() - found[0].len();
            rest.truncate(length);
        }
        while let Some(found) = LAST_WORD.captures(&rest) {
            // A short word at the end can be the title: *Made in US*. Only
            // words about the file are sure.
            if !is_file_word(&found[1].to_lowercase())
                || found[1] == *"New"
                || found[1] == *"Top"
                || found[1] == *"Web"
            {
                break;
            }
            tags.push(' ');
            tags.push_str(&found[1]);
            let length = rest.len() - found[0].len();
            rest.truncate(length);
        }
        let mut cut = Cut::named_in(&tags);
        let mut title = rest;
        // *The Final Cut* is a film, and not a cut of one called *The*.
        if let Some(found) = LAST_CUT.captures(&title)
            && !found["title"].eq_ignore_ascii_case("the")
        {
            cut = cut.or_else(|| Cut::named_in(&found["cut"]));
            title = found["title"].to_owned();
        }
        let ends =
            |one: char| one.is_whitespace() || "-|:\u{2013}".contains(one);
        let words = || split(&tags).map(str::to_lowercase);
        let any = |some: &[&str]| words().any(|word| some.contains(&&*word));
        Self {
            title: tidy(title.trim_matches(ends)),
            year,
            language: words()
                .find(|word| is_language(word))
                .map(|word| language(&word).to_owned()),
            cut,
            height: [
                (2160, &["4k", "uhd", "2160p"][..]),
                (1080, &["fhd", "1080p", "1080i"]),
                (720, &["hd", "720p"]),
                (576, &["576p"]),
                (480, &["sd", "480p"]),
            ]
            .into_iter()
            .find(|(_, some)| any(some))
            .map(|(height, _)| height),
            hdr: any(&["hdr", "hdr10", "hdr10+", "dv"]),
        }
    }

    /// The same name if its last number is the year after all: *Heat 1995*.
    /// Try it only after the plain title, because of *Wonder Woman 1984*.
    pub fn with_bare_year(&self) -> Option<Self> {
        let (title, last) = self.title.rsplit_once(' ')?;
        let year: u16 = last.parse().ok()?;
        let fits = self.year.is_none() && (1880..=2100).contains(&year);
        let ends =
            |one: char| one.is_whitespace() || "-|:\u{2013}".contains(one);
        let title = title.trim_end_matches(ends);
        (fits && !title.is_empty()).then(|| Self {
            title: title.to_owned(),
            year: Some(year),
            ..self.clone()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_has_one_word_whoever_writes_it() {
        for name in
            ["EN - Heat (1995)", "UK | Heat (1995)", "ENG - Heat (1995)"]
        {
            let read = Name::read(name);
            assert_eq!(read.title, "Heat", "{name}");
            assert_eq!(read.language.as_deref(), Some("en"), "{name}");
        }
        assert_eq!(language("ger"), language("deu"));
        assert_eq!(language("tl"), "tl", "one that has a single word");
    }

    fn read(name: &str) -> (String, Option<u16>) {
        let read = Name::read(name);
        (read.title, read.year)
    }

    #[test]
    fn a_title_is_found_among_the_tags() {
        let cases = [
            ("Heat (1995)", "Heat", Some(1995)),
            ("EN - Heat (1995)", "Heat", Some(1995)),
            ("|EN| Heat (1995) [4K HDR]", "Heat", Some(1995)),
            ("EN|4K: Heat (1995)", "Heat", Some(1995)),
            ("[4K] [EN] Heat (1995) MULTI-SUB", "Heat", Some(1995)),
            ("4K-EN - Heat (1995)", "Heat", Some(1995)),
            ("Heat (1995) [EN]", "Heat", Some(1995)),
            ("Heat [EN]", "Heat", None),
            ("Heat 1080p x265", "Heat", None),
            // Numbers and short words that are the title.
            ("1917 (2019)", "1917", Some(2019)),
            ("2012 (2009)", "2012", Some(2009)),
            ("1917", "1917", None),
            ("(2009)", "(2009)", None),
            ("Blade Runner 2049 (2017)", "Blade Runner 2049", Some(2017)),
            ("It (2017)", "It", Some(2017)),
            ("IT (2017)", "IT", Some(2017)),
            ("Made in US", "Made in US", None),
            ("Something New", "Something New", None),
            ("M (1931)", "M", Some(1931)),
            (
                "AI: Artificial Intelligence (2001)",
                "AI: Artificial Intelligence",
                Some(2001),
            ),
            (
                "Mission: Impossible (1996)",
                "Mission: Impossible",
                Some(1996),
            ),
            ("WALL-E (2008)", "WALL-E", Some(2008)),
            (
                "Birds of Prey (and the Other One) (2020)",
                "Birds of Prey (and the Other One)",
                Some(2020),
            ),
            ("Amélie  (2001)", "Amélie", Some(2001)),
        ];
        for (name, title, year) in cases {
            assert_eq!(read(name), (title.to_owned(), year), "{name}");
        }
    }

    #[test]
    fn the_tags_say_what_the_file_is_like() {
        let read = Name::read("|EN| Heat (1995) Director's Cut [4K HDR]");
        assert_eq!(read.language.as_deref(), Some("en"));
        assert_eq!(read.cut, Some(Cut::Directors));
        assert_eq!((read.height, read.hdr), (Some(2160), true));
        let read = Name::read("Heat (1995)");
        assert_eq!((read.height, read.hdr, read.cut), (None, false, None));
        assert_eq!(read.language, None);
    }

    #[test]
    fn a_cut_at_the_end_is_not_part_of_the_title() {
        let read = Name::read("Blade Runner: The Final Cut (1982)");
        assert_eq!(read.title, "Blade Runner");
        assert_eq!(read.cut, Some(Cut::Final));
        // These films are called that.
        for name in ["The Final Cut (2004)", "Final Cut (2022)"] {
            let read = Name::read(name);
            assert_eq!(read.cut, None, "{name}");
            assert!(read.title.ends_with("Final Cut"), "{name}");
        }
    }

    #[test]
    fn a_year_without_brackets_is_a_second_guess() {
        let read = Name::read("Heat 1995");
        assert_eq!(read.title, "Heat 1995");
        let guess = read.with_bare_year();
        let guess = guess.map(|guess| (guess.title, guess.year));
        assert_eq!(guess, Some(("Heat".to_owned(), Some(1995))));
        for name in ["1917", "Heat", "Blade Runner 2049 (2017)"] {
            assert_eq!(Name::read(name).with_bare_year(), None, "{name}");
        }
    }
}
