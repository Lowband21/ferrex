//! Operator-requested, bounded local episode analysis. Every request
//! reauthorizes the selection. Review stores no audio, images or paths from
//! the detector. Accepted results are ordinary reversible corrections.
use super::*;
use ferrex_core::infra::media::catalog_file::{Observation, open_checked};
use ferrex_transcode::alignment::recurring::{Episode, propose};
use std::{collections::HashSet, path::Path, time::Instant};
use tokio::{sync::Mutex, task::JoinHandle};

#[derive(PartialEq)]
struct Key {
    account: Uuid,
    library: Uuid,
    versions: Vec<(ReviewVersion, u64, i64, Option<String>)>,
}

struct Job {
    key: Key,
    started: Instant,
    work: JoinHandle<Vec<SuggestedCorrection>>,
}

static RUNNING: Mutex<Option<Job>> = Mutex::const_new(None);

fn group(rows: &[ReviewInput]) -> Option<()> {
    if !(3..=6).contains(&rows.len()) {
        return None;
    }
    let first = rows.first()?.anime.as_ref()?;
    let mut labels = HashSet::new();
    let mut identities = HashSet::new();
    let mut files = HashSet::new();
    for row in rows {
        let show = row.anime.as_ref()?;
        let label = show.episode.as_deref()?;
        if show.optional
            || show.season == Some(0)
            || label.contains('-')
            || !labels.insert(label)
            || show
                .episode_key
                .as_ref()
                .is_some_and(|k| !identities.insert(k))
            || row.file_key.as_ref().is_some_and(|k| !files.insert(k))
            || show.season != first.season
            || show.series_key != first.series_key
            || (show.series_key.is_none()
                && (show.series.is_none() || show.series != first.series))
            || !(600_000..=5_400_000).contains(&row.duration_ms)
        {
            return None;
        }
    }
    Some(())
}

pub(super) async fn check(
    state: &AppState,
    account: Uuid,
    library: Uuid,
    rows: Vec<ReviewInput>,
) -> Result<(LookupSource, Vec<SuggestedCorrection>)> {
    group(&rows).ok_or_else(|| {
        MediaError::InvalidMedia(
            "Select distinct unmarked episodes of a season".into(),
        )
    })?;
    let key = Key {
        account,
        library,
        versions: rows
            .iter()
            .map(|r| {
                (r.target.clone(), r.bytes, r.modified_ns, r.file_key.clone())
            })
            .collect(),
    };
    let mut lock = RUNNING.lock().await;
    let pending = (LookupSource::Analysing, vec![]);
    if let Some(job) = &*lock {
        if !job.work.is_finished() {
            return Ok(pending);
        }
        let job = lock.take().expect("locked job");
        if job.key == key && job.started.elapsed() < Duration::from_secs(900) {
            return Ok((
                LookupSource::Recurring,
                job.work.await.unwrap_or_default(),
            ));
        }
    }
    let tools = state.playbacks().story_routes().tools().clone();
    let work = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(180), async {
            let mut episodes = vec![];
            for row in &rows {
                let checked = Observation {
                    byte_len: row.bytes as i64,
                    modified_ns: row.modified_ns,
                    file_key: row.file_key.clone(),
                };
                let Ok(file) = open_checked(
                    Path::new(&row.root),
                    Path::new(&row.relative),
                    &checked,
                )
                .await
                else {
                    return vec![];
                };
                episodes.push(Episode {
                    file: file.into_std().await,
                    duration_ms: row.duration_ms,
                });
            }
            let proposals = propose(&tools, &episodes).await;
            rows.iter()
                .zip(proposals)
                .filter_map(|(row, proposal)| {
                    let scenes = [
                        (MarkerKind::Opening, proposal.opening),
                        (MarkerKind::Ending, proposal.ending),
                    ]
                    .into_iter()
                    .filter_map(|(kind, time)| {
                        time.map(|span| Marker {
                            kind,
                            start_ms: span.start,
                            end_ms: span.end,
                        })
                    })
                    .collect::<Vec<_>>();
                    (!scenes.is_empty()).then_some(SuggestedCorrection {
                        id: row.target.id,
                        fields: LocalCorrection {
                            scenes: Some(scenes),
                            ..Default::default()
                        },
                    })
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    });
    *lock = Some(Job {
        key,
        started: Instant::now(),
        work,
    });
    Ok(pending)
}
