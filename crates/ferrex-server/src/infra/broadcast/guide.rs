//! XMLTV identifiers are local to one source. Names are only a fallback if
//! there is a unique display-name match. Never guess between regional feeds.
use super::{
    Problem, Result,
    wire::{Genre, Programme},
};
use chrono::{FixedOffset, NaiveDateTime};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
use uuid::Uuid;

const MAX_AIRINGS: usize = 250_000;

#[derive(Default)]
pub(super) struct Listings {
    names: HashMap<String, Option<String>>,
    by_id: HashMap<String, Vec<Entry>>,
}

struct Entry {
    programme: Programme,
    key: Option<String>,
}

pub(super) fn normalized(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) fn label(s: &str, max: usize) -> String {
    // Some exports repeat a signed stream URL in the display label or a
    // programme description. Drop the entire token before truncating it.
    let cleaned;
    let s = if s.contains("://") || s.contains('=') {
        let mut out = String::new();
        for word in s.split_whitespace() {
            if word.contains("://")
                || (word.contains('=') && {
                    let lowered = word.to_ascii_lowercase();
                    ["username=", "password=", "token=", "?key=", "&key="]
                        .iter()
                        .any(|&key| lowered.contains(key))
                })
            {
                continue;
            }
            if !out.is_empty() {
                out.push(' ');
            }
            out.extend(word.chars().take(max));
            if out.len() >= max * 4 {
                break;
            }
        }
        cleaned = out;
        cleaned.as_str()
    } else {
        s
    };
    s.trim()
        .chars()
        .filter(|c| !c.is_control() || c.is_whitespace())
        .take(max)
        .collect()
}

pub(super) fn airing_id(channel: Uuid, start: i64) -> Uuid {
    Uuid::new_v5(&channel, &start.to_be_bytes())
}

fn instant(value: &str) -> Option<i64> {
    let value = value.trim();
    let count = value.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, zone) = value.split_at(count);
    let datetime = match count {
        12 => NaiveDateTime::parse_from_str(digits, "%Y%m%d%H%M"),
        14 => NaiveDateTime::parse_from_str(digits, "%Y%m%d%H%M%S"),
        _ => return None,
    }
    .ok()?;
    let offset = match zone.trim() {
        "" | "Z" | "UTC" | "GMT" => FixedOffset::east_opt(0)?,
        other => {
            let n = other.replace(':', "");
            if n.len() != 5
                || !matches!(n.as_bytes()[0], b'+' | b'-')
                || !n[1..].bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let h: i32 = n[1..3].parse().ok()?;
            let m: i32 = n[3..].parse().ok()?;
            if m >= 60 {
                return None;
            }
            FixedOffset::east_opt(
                (h * 3600 + m * 60) * if n.starts_with('-') { -1 } else { 1 },
            )?
        }
    };
    Some(datetime.and_local_timezone(offset).single()?.timestamp())
}

fn value(node: Node<'_, '_>, key: &str, max: usize) -> Option<String> {
    node.children()
        .filter(|c| c.has_tag_name(key))
        .filter_map(|e| e.text())
        .map(|text| label(text, max))
        .find(|s| !s.is_empty())
}

fn numbering(n: Node<'_, '_>) -> (Option<u16>, Option<u16>, Option<String>) {
    let mut season = None;
    let mut episode = None;
    let mut key = None;
    for tag in n.children().filter(|c| c.has_tag_name("episode-num")) {
        let text = tag.text().unwrap_or_default().trim();
        match tag.attribute("system").unwrap_or("onscreen") {
            "xmltv_ns" => {
                let mut parts = text.split('.').map(|s| {
                    s.split('/')
                        .next()?
                        .trim()
                        .parse::<u16>()
                        .ok()?
                        .checked_add(1)
                });
                season = parts.next().flatten().or(season);
                episode = parts.next().flatten().or(episode);
            }
            "onscreen" | "common" => {
                let upper = text.to_ascii_uppercase();
                if let Some((s, e)) =
                    upper.trim_start_matches('S').split_once('E')
                {
                    season = season.or_else(|| s.trim().parse().ok());
                    episode = episode.or_else(|| e.trim().parse().ok());
                }
            }
            // SH identifies a show, not an occurrence. Treating it like
            // EP would suppress tomorrow's bulletin after today's capture.
            "dd_progid"
                if text
                    .get(..2)
                    .is_some_and(|s| s.eq_ignore_ascii_case("SH")) => {}
            "dd_progid" | "uniqueid" | "programid"
                if !text.is_empty() && text != "0" =>
            {
                // A redacted URL, a truncated key or a placeholder can be
                // shared by unrelated broadcasts. Fall back to their own
                // episode information instead of suppressing later airings.
                if label(text, 128) == text
                    && !matches!(
                        text.to_ascii_lowercase().as_str(),
                        "null" | "unknown" | "none" | "n/a"
                    )
                {
                    key = Some(text.to_owned());
                }
            }
            _ => {}
        }
    }
    (
        season.filter(|v| *v <= i16::MAX as u16),
        episode.filter(|v| *v <= i16::MAX as u16),
        key,
    )
}

pub(super) fn classify(
    categories: &[String],
    season: Option<u16>,
    episode: Option<u16>,
) -> Genre {
    let categories_lc =
        categories.iter().map(|s| normalized(s)).collect::<Vec<_>>();
    let includes = |terms: &[&str]| {
        categories_lc
            .iter()
            .any(|s| terms.iter().any(|x| s.contains(x)))
    };
    if includes(&["film", "movie", "cinema"]) {
        Genre::Film
    } else if includes(&["sport"]) {
        Genre::Sport
    } else if includes(&["news", "weather", "current affairs"]) {
        Genre::News
    } else if episode.is_some()
        || season.is_some()
        || includes(&["series", "drama", "sitcom"])
    {
        Genre::Series
    } else {
        Genre::Other
    }
}

fn entry(n: Node<'_, '_>) -> Option<Entry> {
    let start = instant(n.attribute("start")?)?;
    let end = n.attribute("stop").map_or(Some(0), instant)?;
    if end != 0 && (end <= start || end - start > 7 * 86400) {
        return None;
    }
    let title = value(n, "title", 256)?;
    let subtitle = value(n, "sub-title", 256);
    let (season, episode, key) = numbering(n);
    let categories: Vec<_> = n
        .children()
        .filter(|c| c.has_tag_name("category"))
        .filter_map(|e| e.text())
        .take(12)
        .map(|s| label(s, 80))
        .collect();
    let genre = classify(&categories, season, episode);
    // Some panels add a placeholder episode number to every programme.
    // An explicit movie category still takes a movie destination.
    let (season, episode) = if genre == Genre::Film {
        (None, None)
    } else {
        (season, episode)
    };
    let has = |name: &str| n.children().any(|c| c.has_tag_name(name));
    let new = if has("previously-shown") {
        Some(false)
    } else if has("new") || has("premiere") {
        Some(true)
    } else {
        None
    };
    let programme = Programme {
        id: Uuid::nil(),
        title,
        start,
        end,
        end_inferred: end == 0,
        subtitle,
        genre,
        new,
        season,
        episode,
        description: value(n, "desc", 2048),
        categories,
        date: value(n, "date", 32),
    };
    Some(Entry { programme, key })
}

impl Listings {
    pub(super) fn parse(input: &str) -> Result<Self> {
        // XMLTV's standard external DTD is descriptive. Never resolve it or
        // permit a provider to install custom entities.
        let cleaned;
        let mut xml = input.trim_start_matches('\u{feff}').trim_start();
        if let Some((head, tail)) = xml.split_once("<!DOCTYPE") {
            let (decl, body) = tail.split_once('>').ok_or(Problem::Format)?;
            if decl.contains('[') || !decl.trim_start().starts_with("tv") {
                return Err(Problem::Format);
            }
            cleaned = format!("{head}{body}");
            xml = &cleaned;
        }
        let doc = Document::parse_with_options(
            xml,
            ParsingOptions {
                nodes_limit: 4_000_000,
                ..Default::default()
            },
        )
        .map_err(|_| Problem::Format)?;
        let tv = doc.root_element();
        if !tv.has_tag_name("tv") {
            return Err(Problem::Format);
        }
        let mut listings = Self::default();
        let mut count = 0;
        for n in tv.children().filter(Node::is_element) {
            if n.has_tag_name("channel") {
                let Some(id) = n.attribute("id") else {
                    continue;
                };
                for display in n
                    .children()
                    .filter(|c| c.has_tag_name("display-name"))
                    .filter_map(|d| d.text())
                {
                    listings
                        .names
                        .entry(normalized(display))
                        .and_modify(|saved| {
                            if saved.as_deref() != Some(id) {
                                *saved = None;
                            }
                        })
                        .or_insert_with(|| Some(id.to_owned()));
                }
            } else if n.has_tag_name("programme") {
                let Some(channel) = n.attribute("channel") else {
                    continue;
                };
                if let Some(e) = entry(n) {
                    count += 1;
                    if count > MAX_AIRINGS {
                        return Err(Problem::Large);
                    }
                    listings
                        .by_id
                        .entry(channel.to_owned())
                        .or_default()
                        .push(e);
                }
            }
        }
        for entries in listings.by_id.values_mut() {
            entries.sort_by_key(|e| e.programme.start);
            entries.dedup_by_key(|e| e.programme.start);
            let mut next = None;
            for e in entries.iter_mut().rev() {
                if e.programme.end == 0 {
                    e.programme.end = next.unwrap_or(0);
                }
                next = Some(e.programme.start);
            }
            entries.retain(|e| {
                e.programme.end > e.programme.start
                    && e.programme.end - e.programme.start <= 7 * 86400
            });
        }
        Ok(listings)
    }

    pub(super) fn match_channel(
        &self,
        id: Option<&str>,
        name: &str,
        manual: Option<&str>,
        channel: Uuid,
    ) -> (Vec<Programme>, HashMap<Uuid, String>) {
        let candidate = manual
            .or_else(|| id.filter(|id| self.by_id.contains_key(*id)))
            .or_else(|| self.names.get(&normalized(name))?.as_deref());
        let Some(rows) = candidate.and_then(|key| self.by_id.get(key)) else {
            return Default::default();
        };
        let mut keys = HashMap::new();
        let programmes = rows
            .iter()
            .map(|entry| {
                let mut airing = entry.programme.clone();
                airing.id = airing_id(channel, airing.start);
                if let Some(key) = entry.key.as_ref() {
                    keys.insert(airing.id, key.clone());
                }
                airing
            })
            .collect();
        (programmes, keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guide_understands_provider_names_dates_missing_stops_and_repeat_evidence()
     {
        let xml = r#"<?xml version="1.0"?><!DOCTYPE tv SYSTEM "xmltv.dtd"><tv>
        <channel id="x"><display-name>Four West</display-name><display-name>Four</display-name></channel>
        <channel id="y"><display-name>Four</display-name></channel>
        <programme channel="x" start="20260811203000 -0400"><title>R &amp; D</title>
        <episode-num system="xmltv_ns"> 1/3 . 2/9 . </episode-num><episode-num system="dd_progid">EP12</episode-num><new/></programme>
        <programme channel="x" start="202608120100 +0000" stop="202608120200"><title><![CDATA[Late]]></title>
        <previously-shown/><new/><category>News</category><episode-num system="dd_progid">SH00012.0000</episode-num></programme>
        <programme channel="x" start="202608120200" stop="202608120300"><title>Unmarked</title>
        <episode-num system="programid">https://station.invalid/airing?token=private</episode-num>
        <episode-num system="uniqueid">unknown</episode-num></programme>
        <programme channel="x" start="broken" stop="7"><title>Bad</title></programme>
        </tv>"#;
        let listings = Listings::parse(xml).unwrap();
        let channel = Uuid::new_v4();
        assert!(
            listings
                .match_channel(None, "Four", None, channel)
                .0
                .is_empty()
        );
        let (items, keys) =
            listings.match_channel(None, " FOUR  west", None, channel);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].title, "R & D");
        assert_eq!(items[0].season, Some(2));
        assert_eq!(items[0].episode, Some(3));
        assert_eq!(keys[&items[0].id], "EP12");
        assert_eq!(items[0].end - items[0].start, 1800);
        assert!(items[0].end_inferred);
        assert!(!items[1].end_inferred);
        assert!(super::super::wire::AirTime::from(&items[0]).end_inferred);
        assert_eq!(items[0].new, Some(true));
        assert_eq!(items[1].genre, Genre::News);
        assert!(!keys.contains_key(&items[1].id));
        assert_eq!(items[1].new, Some(false));
        assert_eq!(items[2].new, None);
        assert!(!keys.contains_key(&items[2].id));
        assert!(
            listings
                .match_channel(Some("x"), "Four West", Some("other"), channel)
                .0
                .is_empty()
        );
        assert_ne!(
            listings
                .match_channel(None, "Four", Some("x"), Uuid::new_v4())
                .0[0]
                .id,
            items[0].id
        );
        assert!(
            Listings::parse("<!DOCTYPE tv [<!ENTITY x 'test'>]><tv/>").is_err()
        );
        assert_eq!(
            instant("20260101010000 +0100"),
            instant("20260101000000 Z")
        );
        assert_eq!(instant("20260101003000 -0060"), None);
    }
}
