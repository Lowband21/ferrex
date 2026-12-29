//! Normalize the parts of release names which carry an episode address.
//! Never treat a resolution or an unmarked year as an episode number.
use super::*;
use std::borrow::Cow;

static NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)第\s*([0-9]{1,5}(?:\.[0-9]{1,3})?)\s*[話话集](v[0-9]{1,3})?",
    )
    .unwrap()
});
static RUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"第\s*([0-9]{1,3})\s*[期季]\s*").unwrap());
static BOXED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)\[\s*(?:#|e(?:p(?:isode)?)?)?\s*([0-9]{1,5}(?:\.[0-9]{1,3})?)(v[0-9]{1,3})?\s*\]"
).unwrap()
});
static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[ ._-])(\d{1,2})x(\d{1,3})(?:-(\d{1,3}))?(?:$|[ ._-])",
    )
    .unwrap()
});
static SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[ ._]+(\d{2,5}(?:\.\d{1,3})?)(v[0-9]{1,3})?$").unwrap()
});

pub(super) fn normalize(stem: &str) -> String {
    let name = stem
        .chars()
        .map(|ch| match ch {
            '０'..='９' => char::from(b'0' + (ch as u32 - '０' as u32) as u8),
            '【' | '［' => '[',
            '】' | '］' => ']',
            '　' => ' ',
            '．' => '.',
            '－' | '–' | '—' => '-',
            other => other,
        })
        .collect::<String>();
    let name = RUN.replace_all(&name, " S$1 ");
    let name = BOXED.replace_all(&name, |c: &regex::Captures<'_>| {
        if LOW_CONFIDENCE.is_match(&c[1]) {
            String::new()
        } else {
            format!(" E{}{} ", &c[1], c.get(2).map_or("", |c| c.as_str()))
        }
    });
    // Release groups sometimes bracket the entire episode marker.
    let name = name.replace("[第", "第");
    let name = NAMED.replace_all(&name, " E$1$2 ");
    NUMBERED
        .replace(&name, |c: &regex::Captures<'_>| {
            let last = c
                .get(3)
                .map(|s| format!("-{} ", s.as_str()))
                .unwrap_or_default();
            format!(" S{}E{}{} ", &c[1], &c[2], last)
        })
        .into_owned()
}

pub(super) fn separated(text: &str, context: bool) -> Cow<'_, str> {
    if !context
        || ABSOLUTE.is_match(text)
        || SEASON.is_match(text)
        || SPECIAL.is_match(text)
        || VIDEO_LABEL.is_match(text)
    {
        return Cow::Borrowed(text);
    }
    let Some(parts) = SUFFIX.captures(text) else {
        return Cow::Borrowed(text);
    };
    let before = text[..parts.get(0).unwrap().start()].trim_end();
    if LOW_CONFIDENCE.is_match(&parts[1])
        || before.is_empty()
        || before.to_ascii_lowercase().ends_with("season")
        || before.to_ascii_lowercase().ends_with("part")
        || before.to_ascii_lowercase().ends_with("vol")
    {
        return Cow::Borrowed(text);
    }
    Cow::Owned(format!(
        "{} - {}{}",
        before,
        &parts[1],
        parts.get(2).map_or("", |c| c.as_str())
    ))
}
