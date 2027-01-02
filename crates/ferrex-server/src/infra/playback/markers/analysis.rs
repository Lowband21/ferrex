//! Turn bounded file-local measurements into review suggestions. The only
//! possible generated offer is a separately approved opening verified anew
//! on this cut. The tail detector never decides finality.
use super::*;
use ferrex_core::{
    api::types::playback::markers::{Evidence, Suggestion},
    database::repositories::playback_markers::{
        Comparison, MarkerAnalysis, MarkerFeatures,
    },
};
use ferrex_transcode::alignment::markers::{
    Analyzer, Error, Role, Tracks, match_theme, transfer_theme,
};
use std::{fs::File, ops::Range};

fn suggestion(
    tracks: Tracks,
    kind: SegmentKind,
    evidence: Evidence,
    observed: Range<u64>,
    safe: Option<Range<u64>>,
) -> Suggestion {
    Suggestion {
        segment: Segment {
            kind,
            start_ms: observed.start,
            end_ms: observed.end,
        },
        evidence,
        safe: safe.map(|r| [r.start, r.end]),
        theme_id: None,
        video: tracks.video,
        audio: tracks.audio,
    }
}

async fn compare(
    features: &MarkerFeatures,
    comparison: Comparison,
    suggestions: &mut Vec<Suggestion>,
) {
    let Comparison { peers, examples } = comparison;
    // One of the eight comparisons verifies the two founding witnesses
    // against each other. Approved examples consume opening votes first.
    const WITNESSES: usize = 7;
    let mut budget = WITNESSES;
    let mut placements = Vec::new();
    if let Some(opening) = &features.opening {
        for example in examples.into_iter().take(WITNESSES) {
            budget -= 1;
            if let Ok(Some(m)) =
                transfer_theme(opening.clone(), example.bytes, example.range)
                    .await
            {
                let mut item = suggestion(
                    m.tracks,
                    SegmentKind::Opening,
                    Evidence::Template,
                    m.observed,
                    m.safe,
                );
                item.theme_id = Some(example.id);
                placements.push(item);
            }
        }
    }
    if placements.len() > 1 {
        // Two competing claims cannot prove which version is playing.
        for p in &mut placements {
            p.safe = None;
        }
    }
    let placed = placements.iter().any(|p| p.safe.is_some());
    suggestions.extend(placements);
    let mut opening_peers = Vec::new();
    let mut ending_peers = Vec::new();
    for p in peers {
        if let Some(opening) = p.opening
            && opening_peers.len() < budget
        {
            opening_peers.push(opening);
        }
        if let Some(ending) = p.ending
            && ending_peers.len() < WITNESSES
        {
            ending_peers.push(ending);
        }
    }
    for (kind, target, peers) in [
        (
            SegmentKind::Opening,
            features.opening.as_ref().filter(|_| !placed),
            opening_peers,
        ),
        (SegmentKind::Ending, features.ending.as_ref(), ending_peers),
    ] {
        if let Some(target) = target
            && peers.len() >= 2
            && let Ok(Some(m)) = match_theme(target.clone(), peers).await
        {
            suggestions.push(suggestion(
                m.tracks,
                kind,
                Evidence::Recurrence,
                m.observed,
                m.safe,
            ));
        }
    }
}

pub(super) async fn analyze(
    store: &PlaybackMarkers,
    job: &MarkerJob,
    tools: &Tools,
    file: Option<&File>,
    read: &MarkerResult,
    stage: &impl Fn(MarkerStage),
) -> Result<Option<MarkerAnalysis>, MarkerFailure> {
    let duration = read.duration_ms;
    let stamp = &read.stamp;
    let chapters = read.chapters.as_deref().unwrap_or_default();
    if job.work == MarkerWork::Match {
        stage(MarkerStage::Matching);
    }
    let retain = job.recurring() && job.policy.cache_mib > 0;
    let cached = if retain {
        store
            .cached(job, stamp)
            .await
            .map_err(|_| MarkerFailure::Storage)?
    } else {
        None
    };
    // With feature storage disabled a retained example can still verify a
    // new opening, but there is no peer cache to justify extracting themes
    // otherwise. Specials and films always use the single-file tail path.
    let ephemeral =
        if job.recurring() && !retain && job.work == MarkerWork::Analyze {
            Some(
                store
                    .comparison(job)
                    .await
                    .map_err(|_| MarkerFailure::Storage)?,
            )
        } else {
            None
        };
    let need_opening =
        retain || ephemeral.as_ref().is_some_and(|c| !c.examples.is_empty());
    let mut suggestions = Vec::new();
    let mut preserve_tail = false;
    let mut preserve_opening = false;
    let features = if job.work == MarkerWork::Match {
        let Some(features) = cached else {
            return Ok(None);
        };
        features
    } else {
        let analyzer =
            Analyzer::new(tools, file.ok_or(MarkerFailure::Source)?, duration)
                .await
                .map_err(|error| match error {
                    Error::Changed => MarkerFailure::Changed,
                    Error::Timeout => MarkerFailure::Timeout,
                    Error::Unsupported => MarkerFailure::Unsupported,
                    _ => MarkerFailure::Header,
                })?;
        let mut features = cached.unwrap_or_default();
        if need_opening && features.opening.is_none() {
            stage(MarkerStage::Opening);
            match analyzer.extract(Role::Opening).await {
                Ok(opening) => features.opening = Some(opening),
                // A short or silent source has no recurring opening.
                // Unsupported tracks must not prevent the tail pass.
                Err(Error::Unsupported) => {}
                Err(Error::Changed) => return Err(MarkerFailure::Changed),
                Err(_) => preserve_opening = true,
            }
        }
        if !job.opening_only(stamp) {
            stage(MarkerStage::Credits);
            let analyzer = analyzer
                .with_named_credits(job.credit_windows(chapters, duration))
                .map_err(|_| MarkerFailure::Header)?;
            let tail = if retain && features.ending.is_none() {
                // One presentation clock, one read of the tail. Do not issue
                // a separate four-minute scan for its recurring theme.
                analyzer.analyze_ending().await.map(|(tail, ending)| {
                    features.ending = ending;
                    tail
                })
            } else {
                analyzer.analyze_tail().await
            };
            match tail {
                Ok(tail) => {
                    for span in tail.uncertain {
                        suggestions.push(suggestion(
                            tail.tracks,
                            SegmentKind::Protected,
                            Evidence::Uncertain,
                            span,
                            None,
                        ));
                    }
                    for span in tail.scenes {
                        suggestions.push(suggestion(
                            tail.tracks,
                            SegmentKind::ExtraScene,
                            Evidence::Interruption,
                            span,
                            None,
                        ));
                    }
                    for c in tail.credits {
                        suggestions.push(suggestion(
                            tail.tracks,
                            SegmentKind::Credits,
                            Evidence::Image,
                            c.observed,
                            c.safe,
                        ));
                    }
                }
                Err(Error::Changed) => return Err(MarkerFailure::Changed),
                Err(error)
                    if features.opening.is_none()
                        && features.ending.is_none() =>
                {
                    return Err(match error {
                        Error::Timeout => MarkerFailure::Timeout,
                        _ => MarkerFailure::Decode,
                    });
                }
                Err(_) => preserve_tail = true,
            }
        }
        features
    };
    if features.opening.is_some() || features.ending.is_some() {
        if job.work != MarkerWork::Match {
            stage(MarkerStage::Matching);
        }
        let against = match ephemeral {
            Some(comparison) => comparison,
            None => store
                .comparison(job)
                .await
                .map_err(|_| MarkerFailure::Storage)?,
        };
        compare(&features, against, &mut suggestions).await;
    }
    suggestions.retain(|s| {
        s.segment.start_ms < s.segment.end_ms && s.segment.end_ms <= duration
    });
    // If a detector exhausts the shared evidence budget, retain every
    // interruption before spending any space on a proposed jump.
    suggestions.sort_by_key(|s| {
        (
            !matches!(s.evidence, Evidence::Uncertain | Evidence::Interruption),
            s.segment.start_ms,
        )
    });
    Ok(Some(MarkerAnalysis {
        preserve_tail,
        preserve_opening,
        features,
        suggestions,
    }))
}
