//! How the whole library would play on a device.

use super::inspector::Inspector;
use ferrex_core::{
    api::types::playback::{CoverageReason, PlaybackCoverage, UnplayableFile},
    database::repositories::media_inspections::Film,
    domain::content_access::AuthorizedCorpus,
    error::MediaError,
};
use ferrex_model::{
    LibraryId,
    playback::{
        defaults::{Kept, PlaybackDefaults},
        device::Device,
        plan::{Method, PlaybackRequest, Quality, Reason},
    },
};
use ferrex_transcode::{
    hardware::Now,
    plan::{Situation, plan},
};
use std::{collections::HashMap, sync::Arc};

const BATCH: i64 = 500;
/// More would not fit on a page.
const LISTED: usize = 100;

pub(super) async fn coverage(
    inspector: &Inspector,
    now: Now,
    device: Device,
    defaults: PlaybackDefaults,
    reader: &AuthorizedCorpus,
) -> Result<PlaybackCoverage, MediaError> {
    let request = Arc::new(PlaybackRequest {
        device,
        audio: None,
        subtitle: None,
        kept: Kept::default(),
        position: None,
        quality: Quality::Auto,
        connection: None,
        limit: None,
        failed: Vec::new(),
        replaces: None,
        still_playing: false,
        pick: None,
        together: false,
    });
    let mut count = Count {
        defaults,
        named: reader.library_ids().to_vec(),
        ..Count::default()
    };
    let mut after = None;
    loop {
        let films = inspector.store().films(after, BATCH).await?;
        let Some(last) = films.last() else { break };
        after = Some(last.media_file_id);
        let (request, now) = (Arc::clone(&request), now.clone());
        // Takes a few tenths of a second for each batch.
        let counted = tokio::task::spawn_blocking(move || {
            for film in films {
                count.add(film, &request, &now);
            }
            count
        });
        count = counted
            .await
            .map_err(|error| MediaError::Internal(error.to_string()))?;
    }
    let progress = inspector.progress().await?;
    let seen = progress.inspected + progress.failed;
    Ok(PlaybackCoverage {
        waiting: progress.files.saturating_sub(seen) as u32,
        unreadable: progress.failed as u32,
        ..count.finish()
    })
}

#[derive(Debug, Default)]
struct Count {
    /// Those of an account that never changed them.
    defaults: PlaybackDefaults,
    /// Libraries whose files the reader may know by name.
    named: Vec<LibraryId>,
    coverage: PlaybackCoverage,
    reasons: HashMap<Reason, u32>,
}

impl Count {
    fn add(&mut self, film: Film, request: &PlaybackRequest, now: &Now) {
        let planned = plan(
            &Situation {
                facts: &film.facts,
                keyframes: film.keyframes.as_ref(),
                files: &[],
                defaults: &self.defaults,
                request,
            },
            now,
        );
        let coverage = &mut self.coverage;
        let (files, reasons) = match planned {
            Ok(plan) => {
                let files = match plan.method {
                    Method::Original => &mut coverage.original,
                    Method::Repackaged => &mut coverage.repackaged,
                    Method::AudioConverted => &mut coverage.audio_converted,
                    Method::VideoConverted => &mut coverage.video_converted,
                };
                (files, plan.reasons)
            }
            Err(refused) => {
                if coverage.unplayable_files.len() < LISTED
                    && self.named.contains(&film.library_id)
                {
                    coverage.unplayable_files.push(UnplayableFile {
                        media_file_id: film.media_file_id,
                        filename: film.filename,
                        reasons: refused.reasons.clone(),
                    });
                }
                (&mut coverage.unplayable, refused.reasons)
            }
        };
        *files += 1;
        for reason in reasons {
            *self.reasons.entry(reason).or_default() += 1;
        }
    }

    fn finish(self) -> PlaybackCoverage {
        let mut reasons = self.reasons.into_iter().collect::<Vec<_>>();
        // Sizes and rates differ from film to film; the rare ones say little.
        reasons.sort_by(|(one, files), (other, others)| {
            others
                .cmp(files)
                .then_with(|| one.detail.cmp(&other.detail))
        });
        reasons.truncate(LISTED);
        PlaybackCoverage {
            reasons: reasons
                .into_iter()
                .map(|(Reason { kind, detail }, files)| CoverageReason {
                    kind,
                    detail,
                    files,
                })
                .collect(),
            ..self.coverage
        }
    }
}
