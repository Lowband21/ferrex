//! The forms text subtitles come in, and those players take.
//!
//! What all of them can express is kept: when a line is shown, roughly where,
//! and which words are italic, bold or underlined.

use std::fmt::Write;

/// Words on the screen for a while.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub start_ms: u64,
    pub end_ms: u64,
    pub place: Place,
    /// Marked up as in WebVTT: `<i>`, and `&lt;` for a real `<`.
    pub text: String,
}

/// By its number on a keypad: 2 is the middle of the bottom, 8 of the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place(u8);

impl Default for Place {
    fn default() -> Self {
        Self(2)
    }
}

impl Place {
    fn new(number: u8) -> Option<Self> {
        (1..=9).contains(&number).then_some(Self(number))
    }

    /// The first versions of SubStation Alpha counted in another way.
    fn from_old(number: u8) -> Option<Self> {
        match number {
            1..=3 => Some(Self(number)),
            5..=7 => Some(Self(number + 2)),
            9..=11 => Some(Self(number - 5)),
            _ => None,
        }
    }

    /// The middle of the part of the picture that is `share` of its height
    /// down from the top.
    fn at_height(share: f64) -> Self {
        Self(match share {
            ..0.34 => 8,
            ..0.67 => 5,
            _ => 2,
        })
    }

    fn webvtt(self) -> &'static str {
        match self.0 {
            1 => " position:5% align:left",
            3 => " position:95% align:right",
            4 => " line:50%,center position:5% align:left",
            5 => " line:50%,center",
            6 => " line:50%,center position:95% align:right",
            7 => " line:0 position:5% align:left",
            8 => " line:0",
            9 => " line:0 position:95% align:right",
            _ => "",
        }
    }
}

const BOLD: usize = 0;
const ITALIC: usize = 1;
const UNDERLINE: usize = 2;
const TAGS: [char; 3] = ['b', 'i', 'u'];

/// Marks up text while it is read. Tags open and close only around letters,
/// so they always match and an empty line stays empty.
#[derive(Debug, Default)]
struct Markup {
    text: String,
    open: [bool; 3],
    wanted: [bool; 3],
}

impl Markup {
    fn push(&mut self, letter: char) {
        let over = |style: usize| self.open[style] && !self.wanted[style];
        if (0..TAGS.len()).any(over) {
            self.close();
        }
        if !letter.is_whitespace() && self.open != self.wanted {
            self.close();
            for (style, tag) in TAGS.into_iter().enumerate() {
                if self.wanted[style] {
                    let _ = write!(self.text, "<{tag}>");
                }
            }
            self.open = self.wanted;
        }
        match letter {
            '&' => self.text.push_str("&amp;"),
            '<' => self.text.push_str("&lt;"),
            '>' => self.text.push_str("&gt;"),
            // Nothing that would end a line of a playlist or a player.
            '\0' | '\r' | '\u{feff}' => {}
            letter => self.text.push(letter),
        }
    }

    fn close(&mut self) {
        for (style, tag) in TAGS.into_iter().enumerate().rev() {
            if self.open[style] {
                let _ = write!(self.text, "</{tag}>");
            }
        }
        self.open = [false; 3];
    }

    /// Without the empty lines, which would end a line of WebVTT or SubRip.
    fn finish(mut self) -> String {
        self.text.truncate(self.text.trim_end().len());
        self.close();
        let lines = self.text.lines().map(str::trim);
        let lines = lines.filter(|line| !line.is_empty());
        lines.collect::<Vec<_>>().join("\n")
    }
}

/// A time as any of these forms write it, in milliseconds.
fn time(text: &str) -> Option<u64> {
    let mut parts = text.trim().rsplit(':');
    let (seconds, fraction) = {
        let last = parts.next()?;
        last.split_once([',', '.']).unwrap_or((last, "0"))
    };
    let number = |text: &str| text.trim().parse::<u32>().ok().map(u64::from);
    let digits = fraction.trim().get(..3).unwrap_or(fraction.trim());
    let thousandths = number(digits)? * [100, 10, 1][digits.len().max(1) - 1];
    let minutes = parts.next().map_or(Some(0), number)?;
    let hours = parts.next().map_or(Some(0), number)?;
    if parts.next().is_some() {
        return None;
    }
    Some(((hours * 60 + minutes) * 60 + number(seconds)?) * 1000 + thousandths)
}

/// Both times of a line of SubRip or WebVTT, and what follows them.
fn times(line: &str) -> Option<(u64, u64, &str)> {
    let (start, rest) = line.split_once("-->")?;
    let rest = rest.trim_start();
    let (end, rest) = rest
        .find(char::is_whitespace)
        .map_or((rest, ""), |at| rest.split_at(at));
    Some((time(start)?, time(end)?, rest))
}

/// Reads SubRip, as it is found and not only as it should be.
pub(super) fn subrip(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut current: Option<(u64, u64, Vec<&str>)> = None;
    let mut finish = |current: Option<(u64, u64, Vec<&str>)>| {
        if let Some((start_ms, end_ms, text)) = current {
            lines.extend(subrip_line(start_ms, end_ms, &text.join("\n")));
        }
    };
    for line in text.lines() {
        if let Some((start, end, _)) = times(line) {
            if let Some((_, _, text)) = &mut current {
                // The number of this one stands above its times.
                while text.last().is_some_and(|one| one.trim().is_empty()) {
                    text.pop();
                }
                let number = |one: &&str| {
                    !one.trim().is_empty()
                        && one.trim().bytes().all(|one| one.is_ascii_digit())
                };
                if text.last().is_some_and(number) {
                    text.pop();
                }
            }
            finish(current.replace((start, end, Vec::new())));
        } else if let Some((_, _, text)) = &mut current {
            text.push(line);
        }
    }
    finish(current);
    lines
}

/// One line of SubRip, or of WebVTT without its settings.
pub(super) fn subrip_line(
    start_ms: u64,
    end_ms: u64,
    text: &str,
) -> Option<Line> {
    let mut place = Place::default();
    let mut markup = Markup::default();
    let mut rest = text;
    let last = after_last_block(text);
    while let Some(letter) = rest.chars().next() {
        let skipped = match letter {
            '<' => tag(rest, &mut markup),
            '{' if rest.len() <= last => None,
            '{' => override_block(rest).map(|(codes, length)| {
                for (name, value) in overrides(codes) {
                    apply(name, value, &mut markup, &mut place);
                }
                length
            }),
            '&' => entity(rest).map(|(letter, length)| {
                markup.push(letter);
                length
            }),
            _ => None,
        };
        let length = skipped.unwrap_or_else(|| {
            markup.push(letter);
            letter.len_utf8()
        });
        rest = &rest[length..];
    }
    line(start_ms, end_ms, place, markup)
}

/// How much of a text follows its last block. Nobody has to look there for the
/// end of another one, which would take ever longer in a text full of brackets.
fn after_last_block(text: &str) -> usize {
    text.rfind('}').map_or(usize::MAX, |at| text.len() - at)
}

fn line(
    start_ms: u64,
    end_ms: u64,
    place: Place,
    markup: Markup,
) -> Option<Line> {
    let text = markup.finish();
    (end_ms > start_ms && !text.is_empty()).then_some(Line {
        start_ms,
        end_ms,
        place,
        text,
    })
}

/// Follows a tag at the start of `text`. How long it is, unless this is only
/// a `<` in what somebody says.
fn tag(text: &str, markup: &mut Markup) -> Option<usize> {
    let end = text.bytes().take(400).position(|one| one == b'>')?;
    let inside = &text[1..end];
    let closes = inside.starts_with('/');
    let name = inside.trim_start_matches('/');
    let length = name
        .find(|one: char| !one.is_ascii_alphanumeric())
        .unwrap_or(name.len());
    let name = name[..length].to_ascii_lowercase();
    match name.as_str() {
        "b" => markup.wanted[BOLD] = !closes,
        "i" => markup.wanted[ITALIC] = !closes,
        "u" => markup.wanted[UNDERLINE] = !closes,
        "br" => markup.push('\n'),
        "font" | "s" | "c" | "v" | "lang" | "ruby" | "rt" | "span" | "p" => {}
        // The time at which a word is sung.
        _ if name.starts_with(|one: char| one.is_ascii_digit())
            && time(inside).is_some() => {}
        _ => return None,
    }
    Some(end + 1)
}

/// The character a name such as `&amp;` stands for.
fn entity(text: &str) -> Option<(char, usize)> {
    const NAMES: [(&str, char); 9] = [
        ("&amp;", '&'),
        ("&lt;", '<'),
        ("&gt;", '>'),
        ("&quot;", '"'),
        ("&apos;", '\''),
        ("&#39;", '\''),
        ("&nbsp;", '\u{a0}'),
        ("&lrm;", '\u{200e}'),
        ("&rlm;", '\u{200f}'),
    ];
    let found = NAMES.iter().find(|(name, _)| text.starts_with(name));
    found.map(|(name, letter)| (*letter, name.len()))
}

/// The codes in a block such as `{\an8}` at the start of `text`.
fn override_block(text: &str) -> Option<(&str, usize)> {
    if !text[1..].trim_start().starts_with('\\') {
        return None;
    }
    let end = text.find('}')?;
    Some((text[1..end].trim_start(), end + 1))
}

/// Each code of a block, as its name and what follows it.
fn overrides(codes: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = codes;
    std::iter::from_fn(move || {
        rest = &rest[rest.find('\\')? + 1..];
        // Codes inside brackets belong to a change over time.
        let mut depth = 0;
        let end = rest.find(|one| {
            depth += i32::from(one == '(') - i32::from(one == ')');
            one == '\\' && depth <= 0
        });
        let (code, after) = rest.split_at(end.unwrap_or(rest.len()));
        rest = after;
        // `\r` is followed by the name of a style without a break.
        let name = match code.starts_with('r') {
            true => Some(1),
            false => code.find(|one: char| !one.is_ascii_alphabetic()),
        };
        Some(code.split_at(name.unwrap_or(code.len())))
    })
}

fn apply(name: &str, value: &str, markup: &mut Markup, place: &mut Place) {
    let on = value.trim().parse::<u32>().is_ok_and(|one| one > 0);
    let number = || value.trim().parse().ok();
    match name {
        // A weight may stand in for yes.
        "b" => markup.wanted[BOLD] = on,
        "i" => markup.wanted[ITALIC] = on,
        "u" => markup.wanted[UNDERLINE] = on,
        "an" => *place = number().and_then(Place::new).unwrap_or(*place),
        "a" => *place = number().and_then(Place::from_old).unwrap_or(*place),
        _ => {}
    }
}

/// What the header of an Advanced SubStation Alpha script says about how its
/// lines look.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Script {
    /// Its own measure for the height of the picture.
    height: f64,
    styles: Vec<Style>,
    /// The order of the fields of a line in a file.
    fields: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Style {
    name: String,
    flags: [bool; 3],
    place: Place,
}

/// The fields of a line of a script that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Event<'a> {
    pub style: &'a str,
    pub text: &'a str,
}

impl Script {
    pub fn new(text: &str) -> Self {
        // What a script without the setting is drawn for.
        let mut script = Self {
            height: 288.0,
            ..Self::default()
        };
        let mut old = false;
        let mut section = String::new();
        let mut order = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line.to_ascii_lowercase();
                old = section == "[v4 styles]";
                continue;
            }
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let split = || value.split(',').map(str::trim);
            let names = || split().map(str::to_ascii_lowercase).collect();
            match (section.as_str(), name.trim()) {
                ("[script info]", "PlayResY") => {
                    let height = value.trim().parse().ok();
                    let height = height.filter(|one| *one > 0.0);
                    script.height = height.unwrap_or(script.height);
                }
                ("[v4 styles]" | "[v4+ styles]", "Format") => order = names(),
                ("[v4 styles]" | "[v4+ styles]", "Style") => {
                    let values = split().collect::<Vec<_>>();
                    script.styles.push(Style::new(&order, &values, old));
                }
                ("[events]", "Format") => script.fields = names(),
                _ => {}
            }
        }
        script
    }

    /// Reads the lines of a whole script.
    pub fn lines(text: &str) -> Vec<Line> {
        let script = Self::new(text);
        let usual = [
            "layer", "start", "end", "style", "name", "marginl", "marginr",
            "marginv", "effect", "text",
        ];
        let fields = match &script.fields[..] {
            [] => usual.map(String::from).to_vec(),
            fields => fields.to_vec(),
        };
        let place = |name| fields.iter().position(|one| one == name);
        let (Some(start), Some(end)) = (place("start"), place("end")) else {
            return Vec::new();
        };
        let style = place("style");
        let lines = text.lines().filter_map(|line| {
            let line = line.trim_start().strip_prefix("Dialogue:")?;
            // The text comes last and may have commas in it.
            let values = line.splitn(fields.len(), ',').collect::<Vec<_>>();
            let event = Event {
                style: style.and_then(|at| values.get(at)).unwrap_or(&""),
                text: values.get(fields.len() - 1)?,
            };
            let start = time(values.get(start)?)?;
            script.line(start, time(values.get(end)?)?, event)
        });
        tidy(lines.collect())
    }

    pub fn line(
        &self,
        start_ms: u64,
        end_ms: u64,
        event: Event<'_>,
    ) -> Option<Line> {
        let named = |name: &str| {
            let name = name.trim().trim_start_matches('*');
            self.styles.iter().find(|one| one.name == name)
        };
        let plain = Style::default();
        let usual = named(event.style).or(self.styles.first());
        let usual = usual.unwrap_or(&plain);
        let mut place = usual.place;
        let mut markup = Markup {
            wanted: usual.flags,
            ..Markup::default()
        };
        let mut drawing = false;
        let mut rest = event.text;
        let last = after_last_block(rest);
        while let Some(letter) = rest.chars().next() {
            let mut length = letter.len_utf8();
            if letter == '{'
                && rest.len() > last
                && let Some(end) = rest.find('}')
            {
                // Anything else in brackets is a note for its makers.
                for (name, value) in overrides(&rest[1..end]) {
                    match name {
                        "p" => drawing = !matches!(value.trim(), "" | "0"),
                        "r" => {
                            markup.wanted = named(value).unwrap_or(usual).flags;
                        }
                        "pos" | "move" => {
                            let height = value.split(',').nth(1);
                            let height = height.and_then(|one| {
                                let one = one.trim().trim_end_matches(')');
                                one.parse::<f64>().ok()
                            });
                            if let Some(height) = height {
                                place = Place::at_height(height / self.height);
                            }
                        }
                        _ => apply(name, value, &mut markup, &mut place),
                    }
                }
                length = end + 1;
            } else if drawing {
                // The shape of something, not words.
            } else if let Some(code) = rest.strip_prefix('\\')
                && let Some(code @ ('N' | 'n' | 'h')) = code.chars().next()
            {
                markup.push(match code {
                    'N' => '\n',
                    'n' => ' ',
                    _ => '\u{a0}',
                });
                length = 2;
            } else {
                markup.push(letter);
            }
            rest = &rest[length..];
        }
        line(start_ms, end_ms, place, markup)
    }
}

impl Style {
    fn new(order: &[String], values: &[&str], old: bool) -> Self {
        let value = |name| {
            let at = order.iter().position(|one| one == name)?;
            values.get(at).copied()
        };
        let on = |name| value(name).is_some_and(|one| one != "0");
        let place = value("alignment").and_then(|one| one.parse().ok());
        Self {
            name: value("name").unwrap_or("").trim_start_matches('*').into(),
            flags: [on("bold"), on("italic"), on("underline")],
            place: place
                .and_then(if old { Place::from_old } else { Place::new })
                .unwrap_or_default(),
        }
    }
}

/// Reads one sample of 3GPP timed text, which MP4 files hold.
pub(super) fn timed_text(
    start_ms: u64,
    end_ms: u64,
    sample: &[u8],
) -> Option<Line> {
    let (length, rest) = sample.split_first_chunk::<2>()?;
    let length = usize::from(u16::from_be_bytes(*length)).min(rest.len());
    let (text, boxes) = rest.split_at(length);
    let text = decode_marked(text)
        .unwrap_or_else(|| String::from_utf8_lossy(text).into_owned());
    let styles = crate::mp4::boxes(boxes)
        .map_while(Result::ok)
        .find(|(kind, _)| *kind == b"styl")
        .and_then(|(_, body)| body.get(2..))
        .map(|entries| entries.as_chunks::<12>().0)
        .unwrap_or_default();
    let mut markup = Markup::default();
    for (n, letter) in text.chars().enumerate() {
        let style = styles.iter().find(|one| {
            let from = usize::from(u16::from_be_bytes([one[0], one[1]]));
            let to = usize::from(u16::from_be_bytes([one[2], one[3]]));
            (from..to).contains(&n)
        });
        let flags = style.map_or(0, |one| one[6]);
        markup.wanted = [flags & 1 != 0, flags & 2 != 0, flags & 4 != 0];
        markup.push(letter);
    }
    line(start_ms, end_ms, Place::default(), markup)
}

/// Text that says itself how it is encoded.
pub(super) fn decode_marked(bytes: &[u8]) -> Option<String> {
    let wide = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units = bytes.as_chunks::<2>().0.iter().map(|one| read(*one));
        char::decode_utf16(units)
            .map(|one| one.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
    };
    match bytes {
        [0xef, 0xbb, 0xbf, rest @ ..] => {
            Some(String::from_utf8_lossy(rest).into_owned())
        }
        [0xff, 0xfe, rest @ ..] => Some(wide(rest, u16::from_le_bytes)),
        [0xfe, 0xff, rest @ ..] => Some(wide(rest, u16::from_be_bytes)),
        _ => None,
    }
}

/// Reads a file of WebVTT.
pub(super) fn webvtt(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut rest = text.lines();
    while let Some(line) = rest.next() {
        let Some((start, end, settings)) = times(line) else {
            continue;
        };
        let text = rest
            .by_ref()
            .take_while(|line| !line.trim().is_empty())
            .collect::<Vec<_>>();
        lines.extend(webvtt_line(start, end, settings, &text.join("\n")));
    }
    lines
}

pub(super) fn webvtt_line(
    start_ms: u64,
    end_ms: u64,
    settings: &str,
    text: &str,
) -> Option<Line> {
    let mut line = subrip_line(start_ms, end_ms, text)?;
    let height = settings.split_whitespace().find_map(|one| {
        let place = one.strip_prefix("line:")?.split(',').next()?;
        Some(match place.strip_suffix('%') {
            Some(share) => share.parse::<f64>().ok()? / 100.0,
            // Counted from the top, or from the bottom when negative.
            None => f64::from(!(0..8).contains(&place.parse::<i32>().ok()?)),
        })
    });
    line.place = height.map_or(line.place, Place::at_height);
    Some(line)
}

/// Joins what was cut into many short lines, and drops what stands there
/// twice: scripts do both to move or outline words.
pub(super) fn tidy(mut lines: Vec<Line>) -> Vec<Line> {
    const TOGETHER_MS: u64 = 50;
    lines.sort_by_key(|line| line.start_ms);
    let mut tidy = Vec::<Line>::with_capacity(lines.len());
    // Those that may still go on.
    let mut last = Vec::<usize>::new();
    for line in lines {
        last.retain(|n| tidy[*n].end_ms + TOGETHER_MS >= line.start_ms);
        let same = last.iter().find(|n| {
            let one = &tidy[**n];
            one.text == line.text && one.place == line.place
        });
        if let Some(n) = same {
            let end = &mut tidy[*n].end_ms;
            *end = (*end).max(line.end_ms);
        } else {
            last.push(tidy.len());
            tidy.push(line);
        }
    }
    tidy
}

fn clock(ms: u64, point: char) -> String {
    let (seconds, ms) = (ms / 1000, ms % 1000);
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    let (hours, minutes) = (minutes / 60, minutes % 60);
    format!("{hours:02}:{minutes:02}:{seconds:02}{point}{ms:03}")
}

/// `header` holds whole lines that follow the first one.
pub(super) fn to_webvtt(lines: &[Line], header: &str) -> String {
    let mut out = format!("WEBVTT\n{header}");
    for line in lines {
        let _ = write!(
            out,
            "\n{} --> {}{}\n{}\n",
            clock(line.start_ms, '.'),
            clock(line.end_ms, '.'),
            line.place.webvtt(),
            line.text
        );
    }
    out
}

pub(super) fn to_subrip(lines: &[Line]) -> String {
    let mut out = String::new();
    for (n, line) in lines.iter().enumerate() {
        let place = match line.place {
            Place(2) => String::new(),
            Place(place) => format!("{{\\an{place}}}"),
        };
        let text = line.text.replace("&lt;", "<").replace("&gt;", ">");
        let _ = write!(
            out,
            "{}\n{} --> {}\n{place}{}\n\n",
            n + 1,
            clock(line.start_ms, ','),
            clock(line.end_ms, ','),
            text.replace("&amp;", "&")
        );
    }
    out
}

/// A line of a script the way a file has it.
pub(super) fn script_line(start_ms: u64, end_ms: u64, fields: &str) -> String {
    let clock = |ms: u64| {
        let text = clock(ms / 10 * 10, '.');
        // One digit for the hours and two after the point.
        let text = text.strip_prefix('0').unwrap_or(&text);
        text[..text.len() - 1].to_owned()
    };
    let (layer, rest) = fields.split_once(',').unwrap_or(("0", fields));
    format!(
        "Dialogue: {layer},{},{},{rest}\n",
        clock(start_ms),
        clock(end_ms)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_full_of_brackets_takes_no_longer_than_others() {
        let start = std::time::Instant::now();
        for one in ["{\\", "{", "{}", "<\u{e9}", "{ ", "&"] {
            let text = one.repeat((1 << 20) / one.len());
            subrip_line(0, 1, &text);
        }
        // Each of them would take minutes if every bracket was looked for in
        // all of the rest. A busy machine needs some seconds for them.
        assert!(start.elapsed().as_secs() < 60);
    }

    fn told(lines: &[Line]) -> Vec<(u64, u64, u8, &str)> {
        let lines = lines.iter();
        lines
            .map(|one| (one.start_ms, one.end_ms, one.place.0, &*one.text))
            .collect()
    }

    #[test]
    fn subrip_is_read_as_it_is_found() {
        let text = "1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Hello\r\n\r\n\
            2\r\nthere</i> & <b>you</B>\r\n\r\n\
            7\n0:0:4.5 --> 0:0:5,25 X1:10\n{\\an8}<font color=\"red\">1 < 2</font>\n5\n\n\
            8\n00:00:06,000 --> 00:00:07,000\n<i> </i>\n\n\
            9\n01:00:00,000 --> 01:00:01,000\n- Who?\n<i>- Me -->\n\n10\n";
        assert_eq!(
            told(&subrip(text)),
            [
                (1500, 3000, 2, "<i>Hello\n2\nthere</i> &amp; <b>you</b>"),
                (4500, 5250, 8, "1 &lt; 2\n5"),
                (3_600_000, 3_601_000, 2, "- Who?\n<i>- Me --&gt;\n10</i>"),
            ]
        );
        assert_eq!(subrip("nothing\n-->\nof the --> kind"), []);
    }

    const SCRIPT: &str = "[Script Info]\nPlayResY: 1000\n\n[V4+ Styles]\n\
        Format: Name, Fontname, Bold, Italic, Underline, Alignment\n\
        Style: Default,Arial,0,0,0,2\nStyle: Thought,Arial,0,-1,0,8\n\n\
        [Events]\nFormat: Layer, Start, End, Style, Name, Effect, Text\n";

    #[test]
    fn a_script_becomes_plain_lines() {
        let script = [
            "0,0:00:01.00,0:00:02.50,Default,,,Hello, {\\i1}you{\\i0}\\Nthere",
            "0,0:00:03.00,0:00:04.00,Thought,,,Aside {\\rDefault}loud{a note}",
            "0,0:00:05.00,0:00:06.00,Default,,,{\\p1}m 0 0 l 9 9{\\p0}",
            "0,0:00:07.00,0:00:07.04,Default,,,{\\pos(10,90)\\t(0,9,\\b1)}Sign",
            "1,0:00:07.00,0:00:07.04,Default,,,{\\move(1,99,2,9)}Sign",
            "0,0:00:07.04,0:00:07.08,Default,,,{\\pos(10,95)}Sign",
            "0,0:00:08.00,0:00:09.00,Default,,,{\\an5\\b700}Boo\\hhoo\\",
        ];
        let script = script.map(|line| format!("Dialogue: {line}\n")).concat();
        assert_eq!(
            told(&Script::lines(&format!("{SCRIPT}{script}Comment: no\n"))),
            [
                (1000, 2500, 2, "Hello, <i>you</i>\nthere"),
                (3000, 4000, 8, "<i>Aside </i>loud"),
                (7000, 7080, 8, "Sign"),
                (8000, 9000, 5, "<b>Boo\u{a0}hoo\\</b>"),
            ]
        );
    }

    #[test]
    fn an_old_script_counts_places_in_its_own_way() {
        let text = "[V4 Styles]\nFormat: Name, Bold, Italic, Alignment\n\
            Style: Top,0,0,6\n[Events]\n\
            Format: Marked, Start, End, Style, Text\n\
            Dialogue: Marked=0,0:00:01.00,0:00:02.00,*Top,Up\n\
            Dialogue: Marked=0,0:00:03.00,0:00:04.00,Other,{\\a10}Middle\n";
        assert_eq!(
            told(&Script::lines(text)),
            [(1000, 2000, 8, "Up"), (3000, 4000, 5, "Middle")]
        );
    }

    #[test]
    fn timed_text_keeps_its_styles() {
        let mut sample = vec![0, 11];
        sample.extend("Héy you".as_bytes());
        sample.extend(b"\0\0\0");
        sample.extend(22u32.to_be_bytes());
        sample.extend(b"styl");
        sample.extend([0, 1, 0, 4, 0, 7, 0, 1, 2, 18, 255, 255, 255, 255]);
        let line = timed_text(0, 1000, &sample).unwrap();
        assert_eq!(line.text, "Héy <i>you</i>");
        assert_eq!(timed_text(0, 1000, &[0, 0]), None);
        assert_eq!(timed_text(0, 1000, &[0]), None);
        let wide = [0, 6, 0xfe, 0xff, 0, b'a', 0x26, 0x6a];
        assert_eq!(timed_text(0, 1000, &wide).unwrap().text, "a♪");
    }

    #[test]
    fn webvtt_goes_in_and_out() {
        let text = "WEBVTT - some film\n\nSTYLE\n::cue { color: red }\n\n\
            NOTE a note\n\none\n00:01.000 --> 00:02.000 line:10% align:left\n\
            <v Ann>Up &amp; <c.yellow>away</c>\n\n\
            01:00:00.000 --> 01:00:01.000 line:-2\nDown\n<00:00:01.000>now\n";
        let lines = webvtt(text);
        assert_eq!(
            to_webvtt(&lines, "X-SOMETHING\n"),
            "WEBVTT\nX-SOMETHING\n\n\
             00:00:01.000 --> 00:00:02.000 line:0\nUp &amp; away\n\n\
             01:00:00.000 --> 01:00:01.000\nDown\nnow\n"
        );
        assert_eq!(
            to_subrip(&lines),
            "1\n00:00:01,000 --> 00:00:02,000\n{\\an8}Up & away\n\n\
             2\n01:00:00,000 --> 01:00:01,000\nDown\nnow\n\n"
        );
    }

    #[test]
    fn a_line_goes_back_into_a_script() {
        assert_eq!(
            script_line(3_661_239, 3_662_000, "0,Default,,0,0,0,,Hi, you"),
            "Dialogue: 0,1:01:01.23,1:01:02.00,Default,,0,0,0,,Hi, you\n"
        );
    }
}
