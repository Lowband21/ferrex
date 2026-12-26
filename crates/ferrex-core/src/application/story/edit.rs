//! Pure timeline operations for portable story instructions.
//! Explicit edits and spoiler-protected links have different entry points.
//! None of these functions resolve files or grant permission to play them.

use super::{Clip, MAX_CLIPS, MAX_REEL_MS, Reel, Span};
use crate::api::types::story::edit::{Binding, MIN_SCENE_MS, Manifest, Scene};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub start_ms: u64,
    pub total_ms: u64,
    pub next_ms: Option<u64>,
    pub reel: Reel,
}

fn local(scene: &Scene, files: &[Binding]) -> Option<Clip> {
    Some(Clip {
        file: files.get(scene.source as usize)?.file_id,
        start_ms: scene.start_ms,
        end_ms: scene.end_ms,
    })
}

/// Split the requested edit into finite, independently decodable windows.
/// Never leave a sub-frame fragment for the next window. A manual seek into
/// the final half-second of a scene includes up to that much preroll.
pub fn page(
    edit: &Manifest,
    files: &[Binding],
    position_ms: u64,
) -> Option<Page> {
    let total_ms = edit.duration_ms()?;
    if files.len() != edit.editions.len() || position_ms >= total_ms {
        return None;
    }
    let mut start_ms = position_ms;
    let mut skip = position_ms;
    let mut budget = MAX_REEL_MS;
    let mut clips = vec![];
    let instructions = &edit.instructions;
    for index in &instructions.order {
        let mut clip = local(instructions.scene(*index)?, files)?;
        let length = clip.end_ms - clip.start_ms;
        if skip >= length {
            skip -= length;
            continue;
        }
        if budget < MIN_SCENE_MS || clips.len() == MAX_CLIPS {
            break;
        }
        let offset = skip.min(length - MIN_SCENE_MS);
        start_ms -= skip - offset;
        clip.start_ms += offset;
        skip = 0;
        let remaining = clip.end_ms - clip.start_ms;
        let take = if remaining > budget {
            budget.min(remaining - MIN_SCENE_MS)
        } else {
            remaining
        };
        if take < MIN_SCENE_MS {
            break;
        }
        clip.end_ms = clip.start_ms + take;
        clips.push(clip);
        budget -= take;
        if remaining != take {
            break;
        }
    }
    let end_ms = start_ms + (MAX_REEL_MS - budget);
    (!clips.is_empty() && end_ms > position_ms && end_ms <= total_ms).then_some(
        Page {
            start_ms,
            total_ms,
            next_ms: (end_ms < total_ms).then_some(end_ms),
            reel: Reel {
                clips,
                next_offset: None,
            },
        },
    )
}

/// Follow only a link whose complete trigger has just played. All input
/// spans are already restricted to the current and earlier episodes.
pub fn callback(
    edit: &Manifest,
    files: &[Binding],
    spans: &[Span],
    current: Uuid,
    position_ms: u64,
) -> Option<(u64, Reel)> {
    edit.duration_ms()?;
    if files.len() != edit.editions.len() {
        return None;
    }
    let instructions = &edit.instructions;
    let seen = |index| {
        let clip = local(instructions.scene(index)?, files)?;
        spans
            .iter()
            .any(|span| {
                span.file == clip.file
                    && span.start_ms <= clip.start_ms
                    && clip.end_ms <= span.end_ms
            })
            .then_some(clip)
    };
    instructions
        .links
        .iter()
        .filter_map(|link| {
            let trigger = seen(link.trigger)?;
            if trigger.file != current
                || position_ms.checked_sub(trigger.end_ms)? > 15_000
            {
                return None;
            }
            let earlier = |index: &u16| {
                seen(*index).filter(|clip| {
                    clip.file != current || clip.end_ms <= trigger.start_ms
                })
            };
            if link.requires.iter().any(|index| earlier(index).is_none()) {
                return None;
            }
            let clips = link
                .replay
                .iter()
                .map(earlier)
                .collect::<Option<Vec<_>>>()?;
            Some((
                trigger.end_ms,
                Reel {
                    clips,
                    next_offset: None,
                },
            ))
        })
        .max_by_key(|(end, _)| *end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::story::edit::{
        Edition, Instructions, Link, VERSION, Work,
    };

    fn fixture(lengths: &[u64]) -> (Manifest, Vec<Binding>) {
        let scenes = lengths
            .iter()
            .enumerate()
            .map(|(i, ms)| {
                let start_ms = i as u64 * 1_000_000;
                Scene {
                    source: 0,
                    start_ms,
                    end_ms: start_ms + ms,
                }
            })
            .collect();
        let order = (0..lengths.len() as u16).collect();
        (
            Manifest {
                version: VERSION,
                editions: vec![Edition {
                    work: Work::Unknown {},
                    sha256: "a".repeat(64),
                    duration_ms: 600_000_000,
                }],
                instructions: Instructions {
                    scenes,
                    order,
                    links: vec![],
                },
            },
            vec![Binding {
                file_id: Uuid::now_v7(),
                revision: String::new(),
            }],
        )
    }

    #[test]
    fn a_continuous_clock_survives_limits_reordering_and_repeat_visits() {
        for durations in [
            vec![90_001, 89_999, 501, 640_003, 70_000],
            vec![500; 55],
            vec![89_499, 970, 90_499, 90_500, 1000],
            // Repeating the first scene reaches both limits exactly.
            // Each of the 512 scenes is 2,531.25 frames at 30 fps.
            vec![84_375; 511],
        ] {
            let (mut edit, files) = fixture(&durations);
            edit.instructions.order.reverse();
            edit.instructions.order.push(0);
            let expected: Vec<Clip> = edit
                .instructions
                .order
                .iter()
                .map(|i| {
                    local(edit.instructions.scene(*i).unwrap(), &files).unwrap()
                })
                .collect();
            let mut actual: Vec<Clip> = vec![];
            let mut at = 0;
            while let Some(p) = page(&edit, &files, at) {
                assert_eq!(p.start_ms, at);
                assert!(p.reel.clips.len() <= MAX_CLIPS);
                for clip in p.reel.clips {
                    assert!(clip.end_ms - clip.start_ms >= MIN_SCENE_MS);
                    at += clip.end_ms - clip.start_ms;
                    if let Some(last) =
                        actual.last_mut().filter(|l| l.end_ms == clip.start_ms)
                    {
                        last.end_ms = clip.end_ms;
                    } else {
                        actual.push(clip);
                    }
                }
                assert!(at - p.start_ms <= MAX_REEL_MS);
                assert_eq!(p.next_ms.unwrap_or(p.total_ms), at);
            }
            assert_eq!(actual, expected);
            assert_eq!(Some(at), edit.duration_ms());
        }
    }

    #[test]
    fn every_link_needs_separate_proof_for_reveal_setup_and_context() {
        let (mut edit, files) = fixture(&[3000, 3000, 3000]);
        edit.instructions.links = vec![Link {
            trigger: 2,
            requires: vec![1],
            replay: vec![0],
        }];
        edit.instructions.order.clear();
        let file = files[0].file_id;
        let all: Vec<_> = edit
            .instructions
            .scenes
            .iter()
            .map(|s| Span {
                file,
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                cues: vec![],
            })
            .collect();
        let recall =
            |spans: &[Span], at| callback(&edit, &files, spans, file, at);
        assert!(recall(&all, 2_003_000).is_some());
        assert!(recall(&all, 2_002_999).is_none());
        assert!(recall(&all, 2_018_001).is_none());
        for i in 0..3 {
            let mut partial = all.clone();
            partial[i].start_ms += 1;
            assert!(recall(&partial, 2_003_000).is_none());
        }
        assert!(page(&edit, &files, 0).is_none());
    }

    #[test]
    fn seeks_and_untrusted_manifests_never_make_a_short_or_out_of_bounds_clip()
    {
        let (mut edit, files) = fixture(&[4000, 7000]);
        assert_eq!(page(&edit, &files, 3_999).unwrap().start_ms, 3500);
        assert_eq!(page(&edit, &files, 4_000).unwrap().start_ms, 4000);
        assert!(page(&edit, &files, u64::MAX).is_none());
        edit.instructions.scenes[0].end_ms = u64::MAX;
        assert!(page(&edit, &files, 0).is_none());
        edit.instructions.scenes[0].end_ms = 4000;
        edit.instructions.order.push(u16::MAX);
        assert!(page(&edit, &files, 0).is_none());
    }
}
