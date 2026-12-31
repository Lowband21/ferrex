//! The MPEG transport carries three letters. HLS variants can declare a
//! short language or a regional tag. Use one table in both directions so
//! live subtitles and finished tracks keep the same language.
//!
//! ISO 639 crosswalk (alpha-2, terminological, optional bibliographic).
//! https://www.loc.gov/standards/iso639-2/ISO-639-2_utf-8.txt

const CODES: &[(&str, &str, &str)] = &[
    ("aa", "aar", ""),
    ("ab", "abk", ""),
    ("ae", "ave", ""),
    ("af", "afr", ""),
    ("ak", "aka", ""),
    ("am", "amh", ""),
    ("an", "arg", ""),
    ("ar", "ara", ""),
    ("as", "asm", ""),
    ("av", "ava", ""),
    ("ay", "aym", ""),
    ("az", "aze", ""),
    ("ba", "bak", ""),
    ("be", "bel", ""),
    ("bg", "bul", ""),
    ("bi", "bis", ""),
    ("bm", "bam", ""),
    ("bn", "ben", ""),
    ("bo", "bod", "tib"),
    ("br", "bre", ""),
    ("bs", "bos", ""),
    ("ca", "cat", ""),
    ("ce", "che", ""),
    ("ch", "cha", ""),
    ("co", "cos", ""),
    ("cr", "cre", ""),
    ("cs", "ces", "cze"),
    ("cu", "chu", ""),
    ("cv", "chv", ""),
    ("cy", "cym", "wel"),
    ("da", "dan", ""),
    ("de", "deu", "ger"),
    ("dv", "div", ""),
    ("dz", "dzo", ""),
    ("ee", "ewe", ""),
    ("el", "ell", "gre"),
    ("en", "eng", ""),
    ("eo", "epo", ""),
    ("es", "spa", ""),
    ("et", "est", ""),
    ("eu", "eus", "baq"),
    ("fa", "fas", "per"),
    ("ff", "ful", ""),
    ("fi", "fin", ""),
    ("fj", "fij", ""),
    ("fo", "fao", ""),
    ("fr", "fra", "fre"),
    ("fy", "fry", ""),
    ("ga", "gle", ""),
    ("gd", "gla", ""),
    ("gl", "glg", ""),
    ("gn", "grn", ""),
    ("gu", "guj", ""),
    ("gv", "glv", ""),
    ("ha", "hau", ""),
    ("he", "heb", ""),
    ("hi", "hin", ""),
    ("ho", "hmo", ""),
    ("hr", "hrv", ""),
    ("ht", "hat", ""),
    ("hu", "hun", ""),
    ("hy", "hye", "arm"),
    ("hz", "her", ""),
    ("ia", "ina", ""),
    ("id", "ind", ""),
    ("ie", "ile", ""),
    ("ig", "ibo", ""),
    ("ii", "iii", ""),
    ("ik", "ipk", ""),
    ("io", "ido", ""),
    ("is", "isl", "ice"),
    ("it", "ita", ""),
    ("iu", "iku", ""),
    ("ja", "jpn", ""),
    ("jv", "jav", ""),
    ("ka", "kat", "geo"),
    ("kg", "kon", ""),
    ("ki", "kik", ""),
    ("kj", "kua", ""),
    ("kk", "kaz", ""),
    ("kl", "kal", ""),
    ("km", "khm", ""),
    ("kn", "kan", ""),
    ("ko", "kor", ""),
    ("kr", "kau", ""),
    ("ks", "kas", ""),
    ("ku", "kur", ""),
    ("kv", "kom", ""),
    ("kw", "cor", ""),
    ("ky", "kir", ""),
    ("la", "lat", ""),
    ("lb", "ltz", ""),
    ("lg", "lug", ""),
    ("li", "lim", ""),
    ("ln", "lin", ""),
    ("lo", "lao", ""),
    ("lt", "lit", ""),
    ("lu", "lub", ""),
    ("lv", "lav", ""),
    ("mg", "mlg", ""),
    ("mh", "mah", ""),
    ("mi", "mri", "mao"),
    ("mk", "mkd", "mac"),
    ("ml", "mal", ""),
    ("mn", "mon", ""),
    ("mr", "mar", ""),
    ("ms", "msa", "may"),
    ("mt", "mlt", ""),
    ("my", "mya", "bur"),
    ("na", "nau", ""),
    ("nb", "nob", ""),
    ("nd", "nde", ""),
    ("ne", "nep", ""),
    ("ng", "ndo", ""),
    ("nl", "nld", "dut"),
    ("nn", "nno", ""),
    ("no", "nor", ""),
    ("nr", "nbl", ""),
    ("nv", "nav", ""),
    ("ny", "nya", ""),
    ("oc", "oci", ""),
    ("oj", "oji", ""),
    ("om", "orm", ""),
    ("or", "ori", ""),
    ("os", "oss", ""),
    ("pa", "pan", ""),
    ("pi", "pli", ""),
    ("pl", "pol", ""),
    ("ps", "pus", ""),
    ("pt", "por", ""),
    ("qu", "que", ""),
    ("rm", "roh", ""),
    ("rn", "run", ""),
    ("ro", "ron", "rum"),
    ("ru", "rus", ""),
    ("rw", "kin", ""),
    ("sa", "san", ""),
    ("sc", "srd", ""),
    ("sd", "snd", ""),
    ("se", "sme", ""),
    ("sg", "sag", ""),
    ("si", "sin", ""),
    ("sk", "slk", "slo"),
    ("sl", "slv", ""),
    ("sm", "smo", ""),
    ("sn", "sna", ""),
    ("so", "som", ""),
    ("sq", "sqi", "alb"),
    ("sr", "srp", ""),
    ("ss", "ssw", ""),
    ("st", "sot", ""),
    ("su", "sun", ""),
    ("sv", "swe", ""),
    ("sw", "swa", ""),
    ("ta", "tam", ""),
    ("te", "tel", ""),
    ("tg", "tgk", ""),
    ("th", "tha", ""),
    ("ti", "tir", ""),
    ("tk", "tuk", ""),
    ("tl", "tgl", ""),
    ("tn", "tsn", ""),
    ("to", "ton", ""),
    ("tr", "tur", ""),
    ("ts", "tso", ""),
    ("tt", "tat", ""),
    ("tw", "twi", ""),
    ("ty", "tah", ""),
    ("ug", "uig", ""),
    ("uk", "ukr", ""),
    ("ur", "urd", ""),
    ("uz", "uzb", ""),
    ("ve", "ven", ""),
    ("vi", "vie", ""),
    ("vo", "vol", ""),
    ("wa", "wln", ""),
    ("wo", "wol", ""),
    ("xh", "xho", ""),
    ("yi", "yid", ""),
    ("yo", "yor", ""),
    ("za", "zha", ""),
    ("zh", "zho", "chi"),
    ("zu", "zul", ""),
];

/// Keep valid three-letter languages without a shorter form, for example
/// Cantonese. Never place the provider's text directly in FFmpeg options.
pub(super) fn transport(tag: &str) -> String {
    let primary = tag
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if primary.len() == 2
        && let Ok(index) =
            CODES.binary_search_by_key(&primary.as_str(), |entry| entry.0)
    {
        return CODES[index].1.into();
    }
    if primary.len() == 3 && primary.bytes().all(|c| c.is_ascii_lowercase()) {
        if let Some(row) = CODES.iter().find(|row| row.2 == primary) {
            return row.1.into();
        }
        return primary;
    }
    "und".into()
}

pub(super) fn hls(code: &str) -> &str {
    if code.len() != 3 || !code.bytes().all(|c| c.is_ascii_lowercase()) {
        return "und";
    }
    CODES
        .iter()
        .find(|row| row.1 == code || row.2 == code)
        .map_or(code, |row| row.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_and_recording_agree_on_language() {
        for &(short, preferred, alternative) in CODES {
            assert_eq!(transport(short), preferred);
            assert_eq!(hls(preferred), short);
            if !alternative.is_empty() {
                assert_eq!(transport(alternative), preferred);
                assert_eq!(hls(alternative), short);
            }
        }
        assert_eq!(transport("pt-BR"), "por");
        assert_eq!(transport("HU_hu"), "hun");
        assert_eq!(transport("yue"), "yue");
        assert_eq!(hls("yue"), "yue");
        assert_eq!(hls("und"), "und");
        assert_eq!(transport(""), "und");
        assert_eq!(transport("fr,xx"), "und");
    }
}
