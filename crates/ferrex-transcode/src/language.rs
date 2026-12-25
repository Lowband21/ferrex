//! Languages by the many names files have for them.

/// The short code, the codes of three letters, the one films use first, and
/// the name in English.
const LANGUAGES: &[(&str, &[&str], &str)] = &[
    ("af", &["afr"], "afrikaans"),
    ("ar", &["ara"], "arabic"),
    ("az", &["aze"], "azerbaijani"),
    ("be", &["bel"], "belarusian"),
    ("bg", &["bul"], "bulgarian"),
    ("bn", &["ben"], "bengali"),
    ("bs", &["bos"], "bosnian"),
    ("ca", &["cat"], "catalan"),
    ("cs", &["cze", "ces"], "czech"),
    ("cy", &["wel", "cym"], "welsh"),
    ("da", &["dan"], "danish"),
    ("de", &["ger", "deu"], "german"),
    ("el", &["gre", "ell"], "greek"),
    ("en", &["eng"], "english"),
    ("es", &["spa"], "spanish"),
    ("et", &["est"], "estonian"),
    ("eu", &["baq", "eus"], "basque"),
    ("fa", &["per", "fas"], "persian"),
    ("fi", &["fin"], "finnish"),
    ("fil", &["fil"], "filipino"),
    ("fr", &["fre", "fra"], "french"),
    ("ga", &["gle"], "irish"),
    ("gl", &["glg"], "galician"),
    ("he", &["heb"], "hebrew"),
    ("hi", &["hin"], "hindi"),
    ("hr", &["hrv"], "croatian"),
    ("hu", &["hun"], "hungarian"),
    ("hy", &["arm", "hye"], "armenian"),
    ("id", &["ind"], "indonesian"),
    ("is", &["ice", "isl"], "icelandic"),
    ("it", &["ita"], "italian"),
    ("ja", &["jpn"], "japanese"),
    ("ka", &["geo", "kat"], "georgian"),
    ("kk", &["kaz"], "kazakh"),
    ("km", &["khm"], "khmer"),
    ("kn", &["kan"], "kannada"),
    ("ko", &["kor"], "korean"),
    ("la", &["lat"], "latin"),
    ("lt", &["lit"], "lithuanian"),
    ("lv", &["lav"], "latvian"),
    ("mk", &["mac", "mkd"], "macedonian"),
    ("ml", &["mal"], "malayalam"),
    ("mn", &["mon"], "mongolian"),
    ("mr", &["mar"], "marathi"),
    ("ms", &["may", "msa"], "malay"),
    ("my", &["bur", "mya"], "burmese"),
    ("nl", &["dut", "nld"], "dutch"),
    ("no", &["nor"], "norwegian"),
    ("nb", &["nob"], "bokmal"),
    ("nn", &["nno"], "nynorsk"),
    ("pa", &["pan"], "punjabi"),
    ("pl", &["pol"], "polish"),
    ("pt", &["por"], "portuguese"),
    ("ro", &["rum", "ron"], "romanian"),
    ("ru", &["rus"], "russian"),
    ("si", &["sin"], "sinhala"),
    ("sk", &["slo", "slk"], "slovak"),
    ("sl", &["slv"], "slovenian"),
    ("sq", &["alb", "sqi"], "albanian"),
    ("sr", &["srp"], "serbian"),
    ("sv", &["swe"], "swedish"),
    ("sw", &["swa"], "swahili"),
    ("ta", &["tam"], "tamil"),
    ("te", &["tel"], "telugu"),
    ("th", &["tha"], "thai"),
    ("tl", &["tgl"], "tagalog"),
    ("tr", &["tur"], "turkish"),
    ("uk", &["ukr"], "ukrainian"),
    ("ur", &["urd"], "urdu"),
    ("uz", &["uzb"], "uzbek"),
    ("vi", &["vie"], "vietnamese"),
    ("yue", &["yue"], "cantonese"),
    ("zh", &["chi", "zho"], "chinese"),
];

type Language = (&'static str, &'static [&'static str], &'static str);

fn find(name: &str) -> Option<&'static Language> {
    LANGUAGES.iter().find(|(short, long, english)| {
        let mut all =
            [*short, *english].into_iter().chain(long.iter().copied());
        all.any(|one| one.eq_ignore_ascii_case(name))
    })
}

fn main_part(tag: &str) -> (&str, &str) {
    let end = tag.find(['-', '_']).unwrap_or(tag.len());
    tag.split_at(end)
}

/// The code most films have for a language: `eng` for `en` and `English`.
pub(crate) fn code(name: &str) -> Option<&'static str> {
    find(name).map(|(_, long, _)| long[0])
}

/// A language without its region, in as few letters as it has: `en` for `eng`,
/// `English` and `en-US`.
pub fn short(language: &str) -> Option<&str> {
    let (main, _) = main_part(language);
    let known = find(main).map_or(main, |(short, ..)| short);
    (!main.is_empty()).then_some(known)
}

/// What people call a language: `English` for `en`, `eng` and `en-US`.
pub fn english(language: &str) -> Option<String> {
    let (.., english) = find(main_part(language).0)?;
    let (first, rest) = english.split_at(1);
    Some(format!("{}{rest}", first.to_ascii_uppercase()))
}

/// A tag as players expect it: `en` for `eng`, and `pt-BR` as it is.
pub(crate) fn tag(language: &str) -> Option<String> {
    let (main, region) = main_part(language);
    let short = find(main).map_or(main, |(short, ..)| short);
    let tag = format!("{short}{}", region.replace('_', "-"));
    let valid = |one: u8| one.is_ascii_alphanumeric() || one == b'-';
    (!main.is_empty() && tag.bytes().all(valid)).then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_language_has_many_names() {
        for name in ["fre", "fra", "French", "FR"] {
            assert_eq!(code(name), Some("fre"), "{name}");
        }
        for name in ["eng", "English", "en-US"] {
            assert_eq!(short(name), Some("en"), "{name}");
            assert_eq!(super::english(name).as_deref(), Some("English"));
        }
        assert_eq!(code("de"), Some("ger"));
        assert_eq!(tag("chi").as_deref(), Some("zh"));
        assert_eq!(tag("por_BR").as_deref(), Some("pt-BR"));
        assert_eq!(tag("tlh").as_deref(), Some("tlh"));
        assert_eq!(tag("en\",URI=\"x"), None);
        assert_eq!(tag(""), None);
    }
}
