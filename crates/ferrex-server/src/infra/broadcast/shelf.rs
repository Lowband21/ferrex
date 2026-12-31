//! Personal viewing order for published programmes. The recorder's booking
//! order remains independent of the viewer, including on a shared library.
use super::wire::{Recording, Status, WatchEdition, WatchGroup};
use ferrex_core::domain::{
    content_access::AuthorizedCorpus, watch::WatchResumePolicy,
};
use sqlx::PgPool;
use std::{cmp::Reverse, collections::HashMap};
use uuid::Uuid;

#[derive(Clone, Copy, Default)]
struct Mark {
    last: i64,
    position: u64,
    watched: bool,
    resume: bool,
}

pub(super) async fn build(
    pool: &PgPool,
    corpus: &AuthorizedCorpus,
    items: &[Recording],
) -> anyhow::Result<Vec<WatchGroup>> {
    let files = items
        .iter()
        .filter(|j| matches!(j.status, Status::Completed | Status::Partial))
        .filter_map(|j| j.media.map(|m| m.file))
        .collect::<Vec<_>>();
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let libraries: Vec<_> = corpus.library_ids().iter().map(|l| l.0).collect();
    let policy = WatchResumePolicy::from_env();
    // Restrict by the exact editions already authorized for this response.
    // Use the same completion projection and ending checks as the library.
    let rows = sqlx::query!(
        r#"SELECT a.recording, coalesce(p.position,0) AS "position!",
                  coalesce(p.last_watched,0) AS "last!",
                  coalesce(ferrex.can_resume_watch(
                      p.position,p.duration,p.ending_file_id IS NOT NULL,$4,$5,$6,$7
                  ),false) AS "resume!",
                  EXISTS (SELECT FROM ferrex.completed_watch_titles c
                          WHERE c.user_id=$1 AND c.media_uuid=f.media_id) AS "watched!"
           FROM ferrex.broadcast_assets a
           JOIN ferrex.media_files f ON f.id=a.file_id AND f.media_id=a.recording
           LEFT JOIN ferrex.user_watch_progress p
             ON p.user_id=$1 AND p.media_uuid=f.media_id
            AND (p.ending_file_id IS NULL OR p.ending_file_id=f.id)
            AND ferrex.watch_source_current(p.ending_file_id,p.ending_source_revision)
           WHERE a.file_id=ANY($2) AND f.library_id=ANY($3)
             AND NOT a.trashed AND f.is_available AND f.tombstoned_at IS NULL"#,
        corpus.account_id(),
        &files,
        &libraries,
        policy.resume_min_position_seconds,
        policy.resume_min_progress_ratio,
        policy.resume_min_remaining_seconds,
        policy.completion_threshold
    ).fetch_all(pool).await?;
    let marks = rows
        .into_iter()
        .map(|row| {
            (
                row.recording,
                Mark {
                    last: row.last,
                    position: if row.position.is_finite() {
                        (row.position * 1000.).round() as u64
                    } else {
                        0
                    },
                    watched: row.watched,
                    resume: row.resume,
                },
            )
        })
        .collect();
    Ok(arrange(items, &marks))
}

fn arrange(
    items: &[Recording],
    marks: &HashMap<Uuid, Mark>,
) -> Vec<WatchGroup> {
    let mut groups = HashMap::<Uuid, Vec<(&Recording, Mark)>>::new();
    for row in items {
        let (Some(media), Some(&mark)) = (row.media, marks.get(&row.id)) else {
            continue;
        };
        if matches!(row.status, Status::Completed | Status::Partial) {
            groups
                .entry(media.series.unwrap_or(media.item))
                .or_default()
                .push((row, mark));
        }
    }
    let mut cards = Vec::with_capacity(groups.len());
    for (id, mut members) in groups {
        // Preserve numbered episode order. A daily timer or an unnumbered
        // bulletin is identified by its air time.
        members.sort_by_key(|(j, _)| {
            (
                j.programme.season,
                j.programme.episode,
                j.programme.start,
                j.id,
            )
        });
        let latest =
            members.iter().max_by_key(|(j, _)| (j.start, j.id)).unwrap();
        let ongoing = members
            .iter()
            .filter(|(_, m)| m.resume)
            .max_by_key(|(j, m)| (m.last, j.start, j.id));
        let next = members
            .iter()
            .find(|(j, m)| !m.watched && j.programme.episode.is_some());
        let recent = members
            .iter()
            .filter(|(_, m)| !m.watched)
            .max_by_key(|(j, _)| (j.start, j.id));
        let (lead, mark) = ongoing.or(next).or(recent).unwrap_or(latest);
        let order = (
            Reverse(mark.resume),
            Reverse(if mark.resume {
                mark.last
            } else {
                latest.0.start
            }),
            id,
        );
        let group = WatchGroup {
            id,
            lead: lead.id,
            editions: members
                .iter()
                .map(|(j, m)| WatchEdition {
                    id: j.id,
                    position_ms: m.position.min(j.duration_ms),
                    watched: m.watched,
                    resume: m.resume,
                })
                .collect(),
        };
        cards.push((order, group));
    }
    cards.sort_by_key(|(order, _)| *order);
    cards.into_iter().map(|(_, g)| g).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::broadcast::wire::Recorder;

    fn episode(index: u16) -> Recording {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../ferrex-api-types/fixtures/broadcast/series.json"
        ))
        .unwrap();
        let mut recorder: Recorder =
            serde_json::from_value(fixture["recorder"].clone()).unwrap();
        let mut item = recorder.recordings.pop().unwrap();
        item.id = Uuid::from_u128(index.into());
        item.programme.episode = Some(index);
        item.start += i64::from(index) * 86_400;
        item.programme.start = item.start;
        item
    }

    #[test]
    fn watch_order_uses_only_available_editions_and_real_progress() {
        let mut jobs =
            [episode(3), episode(2), episode(1), episode(5), episode(4)];
        let [third, second, first, film, trash] =
            jobs.each_ref().map(|job| job.id);
        jobs[3].media.as_mut().unwrap().series = None;
        jobs[3].media.as_mut().unwrap().item = film;
        jobs[4].status = Status::Deleted;
        let mut marks = HashMap::from([
            (film, Mark::default()),
            (
                first,
                Mark {
                    watched: true,
                    ..Mark::default()
                },
            ),
            (second, Mark::default()),
            (trash, Mark::default()),
        ]);
        let groups = arrange(&jobs, &marks);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].lead, film);
        assert_eq!(groups[1].lead, second);
        assert_eq!(groups[1].editions.len(), 2);
        marks.insert(
            third,
            Mark {
                resume: true,
                position: u64::MAX,
                last: 99,
                ..Mark::default()
            },
        );
        marks.insert(
            second,
            Mark {
                resume: true,
                last: 97,
                ..Mark::default()
            },
        );
        let resumed = arrange(&jobs, &marks);
        assert_eq!(resumed[0].lead, third);
        assert_eq!(resumed[0].editions[2].position_ms, jobs[0].duration_ms);
        assert_eq!(resumed[0].editions[0].id, first);
    }

    #[test]
    fn bulletins_start_with_the_latest_unplayed_airing() {
        let mut jobs = [episode(1), episode(3), episode(2)];
        for j in &mut jobs {
            j.programme.episode = None
        }
        let mut marks: HashMap<_, _> =
            jobs.iter().map(|j| (j.id, Mark::default())).collect();
        let latest = jobs[1].id;
        assert_eq!(arrange(&jobs, &marks)[0].lead, latest);
        marks.get_mut(&latest).unwrap().watched = true;
        assert_eq!(arrange(&jobs, &marks)[0].lead, jobs[2].id);
        for mark in marks.values_mut() {
            mark.watched = true
        }
        assert_eq!(arrange(&jobs, &marks)[0].lead, latest);
    }
}
