//! What languages are called, by the letters that sources use for them.

/// Those that providers have, as the server leaves their letters.
const NAMES: [(&str, &str); 45] = [
    ("af", "Afrikaans"),
    ("ar", "Arabic"),
    ("bg", "Bulgarian"),
    ("bn", "Bengali"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("es", "Spanish"),
    ("fa", "Persian"),
    ("fi", "Finnish"),
    ("fil", "Filipino"),
    ("fr", "French"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("is", "Icelandic"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("ku", "Kurdish"),
    ("ml", "Malayalam"),
    ("ms", "Malay"),
    ("nl", "Dutch"),
    ("no", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("sl", "Slovene"),
    ("sq", "Albanian"),
    ("sr", "Serbian"),
    ("sv", "Swedish"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("ua", "Ukrainian"),
    ("ur", "Urdu"),
    ("vi", "Vietnamese"),
    ("zh", "Chinese"),
];

/// Those to choose from while a source does not tell which ones it has.
pub(super) const USUAL: [&str; 8] =
    ["en", "de", "fr", "es", "it", "pt", "nl", "pl"];

/// `German`, or the letters themselves if nobody here knows them.
pub fn name(code: &str) -> String {
    let known = NAMES.iter().find(|(known, _)| *known == code);
    known.map_or_else(|| code.to_uppercase(), |(_, name)| (*name).to_owned())
}

/// `German or English`, in this order.
pub(super) fn names(
    codes: impl IntoIterator<Item = impl AsRef<str>>,
) -> String {
    let all = codes.into_iter().map(|code| name(code.as_ref()));
    super::shown::join(&all.collect::<Vec<_>>(), "or")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_become_the_name_of_a_language() {
        assert_eq!(names(["de"]), "German");
        assert_eq!(names(["de", "en", "ua"]), "German, English or Ukrainian");
        assert_eq!(name("ex"), "EX", "a provider made that up");
        assert!(NAMES.is_sorted(), "each stands here once");
        assert!(USUAL.iter().all(|code| name(code).len() > 2));
    }
}
