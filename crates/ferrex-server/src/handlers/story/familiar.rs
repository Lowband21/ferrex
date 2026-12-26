//! Temporary personal context. A regular pause only checks availability.
//! No dialogue or media from an unwatched episode is read until confirmed.

use super::*;
use tokio::time::{Duration, Instant, timeout, timeout_at};

const MENU_BUDGET: Duration = Duration::from_millis(500);
const PROBE_BUDGET: Duration = Duration::from_secs(4);

async fn earlier(
    state: &AppState,
    auth: &Access,
    current: &Cut,
    limit: usize,
) -> AppResult<Vec<Cut>> {
    repository(state)
        .earlier_episodes(&auth.corpus, current, limit, |file| {
            check_stop(state, &auth.corpus, auth.device, file).is_ok()
        })
        .await
        .map_err(error)
}

pub(super) async fn available(
    state: &AppState,
    auth: &Access,
    current: &Cut,
    played: &Played,
) -> AppResult<Option<bool>> {
    // A sleeping network drive should not hold up the current line.
    if !auth.full {
        return Ok(Some(false));
    }
    let check = async {
        // Resolve just one candidate on a new profile. For returning
        // viewers, look past already covered episodes, up to the same cap
        // that a confirmed request uses. No new media inspection here.
        let limit = played
            .evidence
            .files()
            .count()
            .clamp(1, StoryRepository::MAX_EARLIER);
        for cut in earlier(state, auth, current, limit).await? {
            if !played.spans.iter().any(|s| s.file == cut.file()) {
                return Ok(true);
            }
            let known = state
                .inspector()
                .cached_duration(cut.file(), cut.stamp())
                .await;
            if duration_ms(known)
                .is_none_or(|ms| played.can_extend(cut.file(), ms))
            {
                return Ok(true);
            }
        }
        Ok(false)
    };
    timeout(MENU_BUDGET, check).await.ok().transpose()
}

/// With no dialogue to anchor a recap, the last seconds of a full
/// episode often contain only credits. Sample its last act instead.
/// This is a heuristic, never a prediction of where the credits begin.
fn late_scene(span: &mut story::Span, duration_ms: u64) {
    if duration_ms >= 300_000
        && span.start_ms <= 1_000
        && span.end_ms.abs_diff(duration_ms) <= 1_000
        && span.cues.is_empty()
    {
        span.end_ms = duration_ms - (duration_ms / 10).min(180_000);
    }
}

pub(super) async fn prefer_late_scenes(
    state: &AppState,
    played: &mut Played,
    current: Uuid,
) {
    let mut left = StoryRepository::MAX_EARLIER;
    let deadline = Instant::now() + MENU_BUDGET;
    for span in played.spans.iter_mut().rev() {
        if span.file == current
            || span.start_ms > 1_000
            || span.end_ms < 299_000
            || !span.cues.is_empty()
        {
            continue;
        }
        let Some(cut) = played.evidence.cut(span.file) else {
            continue;
        };
        if cut.episode_numbers().is_none() {
            continue;
        }
        let end = if played.evidence.confirmed_episode(span.file) {
            // A confirmed episode was bounded by the inspector above.
            span.end_ms
        } else {
            if left == 0 {
                continue;
            }
            left -= 1;
            let cached = timeout_at(
                deadline,
                state.inspector().cached_duration(cut.file(), cut.stamp()),
            )
            .await;
            let Some(end) = duration_ms(cached.ok().flatten()) else {
                continue;
            };
            end
        };
        late_scene(span, end);
    }
}

#[test]
fn a_silent_complete_episode_uses_a_late_scene_but_keeps_partial_and_dialogue_tails()
 {
    let mut span = story::Span {
        file: Uuid::new_v4(),
        start_ms: 0,
        end_ms: 1_500_000,
        cues: vec![],
    };
    late_scene(&mut span, 1_900_000);
    assert_eq!(span.end_ms, 1_500_000);
    span.start_ms = 1_400_000;
    late_scene(&mut span, 1_500_000);
    assert_eq!(span.end_ms, 1_500_000);
    span.start_ms = 0;
    span.cues.push(story::Cue {
        start_ms: 1_474_000,
        end_ms: 1_480_000,
        text: "Last line".into(),
    });
    late_scene(&mut span, 1_500_000);
    assert_eq!(span.end_ms, 1_500_000);
    span.cues.clear();
    late_scene(&mut span, 1_500_000);
    assert_eq!(span.end_ms, 1_350_000);
    span.end_ms = 3_600_000;
    late_scene(&mut span, 3_600_000);
    assert_eq!(span.end_ms, 3_420_000);
}

pub(super) async fn played(
    state: &AppState,
    auth: &Access,
    current: &Cut,
    request: &StoryPreview,
) -> AppResult<Played> {
    if !auth.full || !request.include_earlier {
        return Err(AppError::forbidden(
            "Sign in with full access to include earlier episodes.",
        ));
    }
    let until = Instant::now() + PROBE_BUDGET;
    let cuts = timeout_at(
        until,
        earlier(state, auth, current, StoryRepository::MAX_EARLIER),
    )
    .await
    .map_err(|_| busy())??;
    let mut confirmed = Vec::new();
    for cut in cuts {
        match timeout_at(until, duration(state, &cut)).await {
            Ok(Ok(ms)) => confirmed.push((cut, ms)),
            Ok(Err(_)) => continue,
            Err(_) => break,
        }
    }
    repository(state)
        .familiar_played(
            &auth.corpus,
            current,
            request.position_ms,
            request.language.as_deref(),
            state.settings().get(&subtitles::INDEX),
            confirmed,
        )
        .await
        .map_err(error)
}
