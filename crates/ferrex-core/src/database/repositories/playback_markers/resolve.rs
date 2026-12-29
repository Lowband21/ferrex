//! Pure compilation of evidence for a single cut. Everything expensive lives
//! on the publishing side of this boundary. Player requests only bind the
//! projection to the viewer, current settings and playback session.

use super::{
    MarkerMap, MarkerPolicy, Segment, SegmentKind as Kind, Suggestion,
};
use crate::api::types::playback::markers::Evidence;
use ferrex_model::playback::cues::{
    CUE_GUARD_MS, CUES_VERSION, CueKind, ExtraScene, MAX_CUES, MIN_JUMP_MS,
    PlaybackCues, PlaybackOffer,
};
use ferrex_transcode::inspect::Chapter;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Label {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) name: String,
}

/// A missing or malformed label still occupies its interval. Never turn
/// dropped information into proof of an unbroken roll.
pub(super) fn normalize(
    chapters: &[Chapter],
    duration: u64,
) -> Option<Vec<Label>> {
    if chapters.len() > 512 || duration == 0 {
        return None;
    }
    let mut previous = 0;
    let mut remaining = 65536usize;
    let mut labels = Vec::with_capacity(chapters.len());
    for c in chapters {
        if c.start_ms < previous
            || c.start_ms >= c.end_ms
            || c.end_ms > duration
        {
            return None;
        }
        let name = if c.title.len() <= 512 && !c.title.contains('\0') {
            c.title
                .nfkc()
                .flat_map(char::to_lowercase)
                .map(|c| {
                    if matches!(c, '-' | '_' | '‐' | '‑' | '–' | '—') {
                        ' '
                    } else {
                        c
                    }
                })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            String::new()
        };
        remaining = remaining.checked_sub(name.len())?;
        labels.push(Label {
            start: c.start_ms,
            end: c.end_ms,
            name,
        });
        previous = c.end_ms;
    }
    Some(labels)
}

/// Some releases number every roll or tag. Accept one short, explicit
/// ordinal only. Arbitrary text after a known marker can change its meaning.
fn numbered_name(name: &str) -> &str {
    let Some((head, digits)) = name.rsplit_once(' ') else {
        return name;
    };
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    if digits.is_empty()
        || digits.len() > 2
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return name;
    }
    head.strip_suffix(" part").unwrap_or(head)
}

/// Recognize an opening heading separately from accepting its timing. Even
/// a short OP can establish that the preceding Intro is a cold open.
fn opening_lengths(
    name: &str,
    episode: bool,
) -> Option<std::ops::RangeInclusive<u64>> {
    match name {
        "intro" | "opening theme" if episode => Some(8_000..=240_000),
        "op" | "opening" | "オープニング" | "片頭曲" | "片头曲" if episode => {
            Some(40_000..=145_000)
        }
        "opening credits"
        | "opening titles"
        | "title sequence"
        | "générique de début" => Some(1..=600_000),
        _ => None,
    }
}

fn classify(label: &Label, episode: bool, duration: u64) -> Option<Kind> {
    let length = label.end - label.start;
    let late = label.start >= duration / 2;
    let early = label.end <= duration / 2;
    let theme = episode && (40_000..=145_000).contains(&length);
    let name = numbered_name(&label.name);
    if let Some(lengths) = opening_lengths(name, episode) {
        return (early && lengths.contains(&length)).then_some(Kind::Opening);
    }
    let kind = match name {
        "stinger"
        | "mid credits"
        | "mid credits scene"
        | "mid credit scene"
        | "midcredits scene"
        | "after credits scene"
        | "after credit scene"
        | "post credit sequence"
        | "post credits sequence"
        | "after credits"
        | "post credits"
        | "postcredits"
        | "post credit scene"
        | "post credits scene"
        | "postcredits scene"
        | "during credits scene"
        | "scene after credits"
        | "scène post générique"
        | "escena poscréditos"
        | "escena post créditos"
        | "nach dem abspann"
        | "エンドロール後"
        | "おまけ"
        | "彩蛋"
            if late =>
        {
            Kind::ExtraScene
        }
        "credits"
        | "end credits"
        | "ending credits"
        | "closing credits"
        | "end titles"
        | "cast and credits"
        | "générique de fin"
        | "abspann"
        | "créditos finales"
        | "créditos finais"
        | "titoli di coda"
        | "エンドロール"
        | "片尾字幕"
        | "финальные титры"
            if late =>
        {
            Kind::Credits
        }
        "ed" | "ending" | "ending theme" | "エンディング" | "片尾曲"
            if theme && late =>
        {
            Kind::Ending
        }
        "cold open" | "cold opening" if !late => Kind::Protected,
        "recap"
        | "previously"
        | "previously on"
        | "あらすじ"
        | "前回のあらすじ"
        | "récapitulatif"
        | "rückblick"
            if episode && early && length <= 300_000 =>
        {
            Kind::Recap
        }
        "preview"
        | "next episode preview"
        | "next time"
        | "次回予告"
        | "予告"
            if late =>
        {
            Kind::Preview
        }
        _ => return None,
    };
    Some(kind)
}

pub(super) fn recognize(
    labels: &[Label],
    episode: bool,
    duration: u64,
) -> Vec<Segment> {
    let multiple_openings = labels
        .iter()
        .filter(|l| {
            l.start < duration / 2
                && opening_lengths(numbered_name(&l.name), episode).is_some()
        })
        .nth(1)
        .is_some();
    let segments: Vec<_> = labels
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            // A generic "Tag" or "Epilogue" is only meaningful when an
            // explicit roll immediately precedes it on this timeline.
            let kind = classify(l, episode, duration).or_else(|| {
                let prior = labels.get(i.checked_sub(1)?)?;
                (matches!(
                    numbered_name(&l.name),
                    "tag" | "epilogue" | "extra scene" | "bonus scene"
                ) && l.end - l.start <= 300_000
                    && prior.end == l.start
                    && classify(prior, episode, duration).is_some_and(roll))
                .then_some(Kind::ExtraScene)
            })?;
            // Retain the disputed interval so a template cannot fill it.
            let kind = if multiple_openings
                && kind == Kind::Opening
                && numbered_name(&l.name) == "intro"
            {
                Kind::Protected
            } else {
                kind
            };
            Some(Segment {
                kind,
                start_ms: l.start,
                end_ms: l.end,
            })
        })
        .collect();
    if segments.len() > MAX_CUES {
        Vec::new()
    } else {
        segments
    }
}

fn roll(kind: Kind) -> bool {
    matches!(kind, Kind::Credits | Kind::Ending)
}

/// Work backwards. A gap of even one millisecond is unknown. A preview
/// can follow the story but cannot establish a roll by itself.
fn suffix(segments: &[Segment], duration: u64) -> (u64, Option<u64>) {
    let mut edge = duration;
    let mut credits = None;
    for s in segments.iter().rev() {
        if s.end_ms != edge || !(roll(s.kind) || s.kind == Kind::Preview) {
            break;
        }
        edge = s.start_ms;
        if roll(s.kind) {
            credits = Some(edge);
        }
    }
    (edge, credits)
}

pub(super) fn valid(map: &MarkerMap, duration: u64) -> bool {
    if duration == 0 || map.segments.len() > MAX_CUES {
        return false;
    }
    let mut previous = 0;
    let mut scene_end = 0;
    for s in &map.segments {
        if s.start_ms < previous
            || s.end_ms <= s.start_ms
            || s.end_ms > duration
        {
            return false;
        }
        if s.kind == Kind::ExtraScene {
            if s.start_ms.saturating_sub(scene_end) < CUE_GUARD_MS {
                return false;
            }
            scene_end = s.end_ms;
        }
        previous = s.end_ms;
    }
    map.finish_at_ms.is_none_or(|t| {
        t > 0
            && t <= duration
            && t >= scene_end
            && t >= suffix(&map.segments, duration).0
    })
}

#[derive(Serialize, Deserialize)]
enum Decision {
    Reviewed(u64),
    Scene(u64),
    Named(u64),
    Percentage,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Projection {
    /// If unspecified, follow the live title keyword.
    #[serde(default)]
    hint: Option<bool>,
    offers: Vec<PlaybackOffer>,
    scenes: Vec<ExtraScene>,
    first_roll: Option<u64>,
    finish: Decision,
    template: Option<PlaybackOffer>,
}

fn id(file: Uuid, segment: Segment) -> Uuid {
    Uuid::new_v5(
        &file,
        format!("{:?}/{}/{}", segment.kind, segment.start_ms, segment.end_ms)
            .as_bytes(),
    )
}

fn offer(
    file: Uuid,
    segment: Segment,
    from: u64,
    to: u64,
    scene: bool,
) -> Option<PlaybackOffer> {
    let kind = match segment.kind {
        Kind::Opening => CueKind::Opening,
        Kind::Recap => CueKind::Recap,
        Kind::Ending if scene => CueKind::Credits,
        Kind::Ending => CueKind::Ending,
        Kind::Credits => CueKind::Credits,
        _ => return None,
    };
    let until = to.checked_sub(MIN_JUMP_MS)?;
    (from < until).then(|| PlaybackOffer {
        id: id(file, segment),
        kind,
        from_ms: from,
        until_ms: until,
        to_ms: to,
        scene,
        automatic: false,
        theme_id: None,
    })
}

/// A publisher may split a continuous roll into Cast and Closing Credits.
/// A gap, a protected interval or a change into the story ends the route.
/// Only join adjacent explicit credits. A theme has its own control.
fn credit_runs(segments: &[Segment]) -> Vec<Segment> {
    let mut result = Vec::<Segment>::with_capacity(segments.len());
    for &s in segments {
        if let Some(tail) = result.last_mut()
            && tail.kind == Kind::Credits
            && s.kind == Kind::Credits
            && tail.end_ms == s.start_ms
        {
            tail.end_ms = s.end_ms;
        } else {
            result.push(s);
        }
    }
    result
}

pub(super) fn compile(
    file: Uuid,
    duration: u64,
    chapters: &[Segment],
    override_map: Option<&MarkerMap>,
    suggestions: &[Suggestion],
) -> Projection {
    let segments = override_map.map_or(chapters, |m| m.segments.as_slice());
    let route = credit_runs(segments);
    let segments = route.as_slice();
    let first_roll = segments.iter().find(|s| roll(s.kind)).map(|s| s.start_ms);
    let blocked = |from: u64, to: u64| {
        override_map.is_none()
            && suggestions.iter().any(|s| {
                matches!(
                    s.evidence,
                    Evidence::Interruption | Evidence::Uncertain
                ) && s.segment.start_ms < to
                    && s.segment.end_ms > from
            })
    };
    let mut scenes = Vec::new();
    let mut offers = Vec::new();
    let mut last_scene = None;
    for (i, &s) in segments.iter().enumerate() {
        if s.kind == Kind::ExtraScene {
            let target = s.start_ms.saturating_sub(CUE_GUARD_MS);
            // A chapter can start on the picture after a line over black.
            // If the proposed seek is already inside a possible scene,
            // withhold the menu destination as well as the contextual jump.
            // Its known end still protects Resume. Only a reviewed map can
            // replace a disputed time, never the detector on its own.
            if target >= last_scene.unwrap_or(0)
                && s.start_ms >= CUE_GUARD_MS
                && !blocked(target, target)
            {
                scenes.push(ExtraScene {
                    id: id(file, s),
                    target_ms: target,
                    onset_ms: s.start_ms,
                    end_ms: Some(s.end_ms),
                });
            }
            last_scene = Some(s.end_ms);
            continue;
        }
        let next = segments.get(i + 1);
        let to_scene = roll(s.kind)
            && next.is_some_and(|n| {
                n.kind == Kind::ExtraScene && s.end_ms == n.start_ms
            });
        // The last roll has no skip-to-EOF action. A named roll alone does
        // not prove that a gap up to a later scene is safe.
        if s.end_ms == duration || (s.kind == Kind::Credits && !to_scene) {
            continue;
        }
        let from = s.start_ms.saturating_add(CUE_GUARD_MS);
        let to = s.end_ms.saturating_sub(CUE_GUARD_MS);
        // A line starting just before the named scene can consume most
        // of the landing guard without intersecting the jump itself.
        if blocked(s.start_ms, s.end_ms) {
            continue;
        }
        if let Some(o) = offer(file, s, from, to, to_scene) {
            offers.push(o);
        }
    }
    let contrary = blocked(first_roll.unwrap_or(duration), duration);
    let finish = if let Some(t) = override_map.and_then(|m| m.finish_at_ms) {
        Decision::Reviewed(t)
    } else if let Some(t) = last_scene {
        Decision::Scene(t)
    } else if let Some(t) = suffix(segments, duration)
        .1
        .filter(|t| !contrary && *t >= duration - duration / 5)
    {
        Decision::Named(t)
    } else {
        Decision::Percentage
    };
    let template = if override_map.is_none() && offers.len() < MAX_CUES {
        suggestions.iter().find_map(|s| {
            let [from, to] = s.safe?;
            let guarded_start = from.saturating_sub(CUE_GUARD_MS);
            let guarded_end = to.saturating_add(CUE_GUARD_MS);
            if s.evidence != Evidence::Template
                || s.segment.kind != Kind::Opening
                || from < s.segment.start_ms.saturating_add(CUE_GUARD_MS)
                || to > s.segment.end_ms.saturating_sub(CUE_GUARD_MS)
                || s.segment.end_ms > duration
                || s.audio.is_none()
                || to >= duration
                || blocked(guarded_start, guarded_end)
                || segments.iter().any(|m| {
                    m.kind == Kind::Opening
                        || (m.start_ms < guarded_end
                            && m.end_ms > guarded_start)
                })
            {
                return None;
            }
            let mut o = offer(file, s.segment, from, to, false)?;
            o.theme_id = Some(s.theme_id?);
            o.automatic = true;
            Some(o)
        })
    } else {
        None
    };
    // Two observations are useful as a location-free heads-up while the
    // boundary is still in Review. Neither observation grants a timed action.
    // A replacement map, including an empty map, owns the entire timeline.
    let hint = if override_map.is_some() {
        Some(false)
    } else if suggestions.iter().any(|candidate| {
        let at = candidate.segment.start_ms;
        candidate.evidence == Evidence::Interruption
            && candidate.segment.kind == Kind::ExtraScene
            && (first_roll.is_some_and(|roll| roll < at)
                || suggestions.iter().any(|prior| {
                    prior.evidence == Evidence::Image
                        && prior.segment.kind == Kind::Credits
                        && prior.segment.end_ms <= at
                }))
    }) {
        Some(true)
    } else {
        None
    };
    Projection {
        hint,
        offers,
        scenes,
        first_roll,
        finish,
        template,
    }
}

impl Projection {
    pub(super) fn bind(
        mut self,
        file_id: Uuid,
        revision: Uuid,
        duration_ms: u64,
        policy: &MarkerPolicy,
        threshold: f32,
        warning: bool,
        approved: Option<Uuid>,
    ) -> PlaybackCues {
        let p = ((duration_ms as f64 * f64::from(threshold)).round() as u64)
            .clamp(1, duration_ms);
        let finish_at_ms = if policy.completion {
            match self.finish {
                Decision::Reviewed(t) => Some(t),
                Decision::Scene(t) => Some(p.max(t)),
                Decision::Named(t) if !warning => Some(p.min(t)),
                _ => None,
            }
        } else {
            None
        };
        if policy.offers
            && policy.use_templates
            && let Some(o) = self.template
            && approved.is_some()
            && o.theme_id == approved
        {
            self.offers.push(o);
            self.offers.sort_unstable_by_key(|o| o.from_ms);
        }
        if !policy.offers {
            self.offers.clear();
            self.scenes.clear();
        }
        PlaybackCues {
            version: CUES_VERSION,
            file_id,
            session: None,
            revision,
            duration_ms,
            first_credits_ms: self.first_roll,
            finish_at_ms,
            last_position_ms: None,
            scene_hint: self.hint.unwrap_or(warning)
                && policy.offers
                && self.scenes.is_empty(),
            offers: self.offers,
            scenes: self.scenes,
        }
    }
}

#[cfg(test)]
mod tests;
