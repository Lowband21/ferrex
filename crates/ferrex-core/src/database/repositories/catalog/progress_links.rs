//! Review and explicitly join the watched status of approved releases.
//! The actor and source, exact mapping, watch revisions, and bookmarks
//! are all checked anew in the transaction that consumes a preview.
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sources::Selection;
use sqlx::Acquire;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;
mod preview;
mod sources;

/// One provider request covers a movie or a whole season. Apply the same
/// cap when preparing a page and when performing the actual lookups.
pub const MAX_PROGRESS_LOOKUPS: usize = 16;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
pub enum Verify {
    Movie {
        id: u64,
    },
    Episode {
        series: u64,
        season: u16,
        number: u16,
        id: Option<u64>,
    },
}
/// Only constructed by the server after an exact provider lookup. Neither
/// the title nor the ID supplied by a client can authorize a merge.
#[derive(Debug, Clone)]
pub struct Verified {
    pub title: String,
    pub episode: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Link {
    library_id: Uuid,
    subject_id: Uuid,
    item_id: Uuid,
    source_key: String,
    target_key: String,
    episode_id: Option<i64>,
    cut_key: Option<String>,
    additional: Vec<Uuid>,
    label: String,
    destination: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Plan {
    request: ProgressReview,
    selection: Selection,
    links: Vec<Link>,
    impact: ProgressPreview,
    progress: String,
    authority: [i64; 2],
    expected: String,
}

impl Verify {
    fn target(self, proof: &Verified) -> Option<(String, Option<i64>, String)> {
        let title =
            proof.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty()
            || title.len() > 512
            || title.chars().any(char::is_control)
        {
            return None;
        }
        Some(match self {
            Self::Movie { id } if proof.episode.is_none() => (
                format!("v1:tmdb:movie:{id}"),
                None,
                format!("{title} · TMDB movie {id}"),
            ),
            Self::Episode {
                series,
                season,
                number,
                id,
            } => {
                let episode = proof.episode?;
                if episode == 0 || id.is_some_and(|wanted| wanted != episode) {
                    return None;
                }
                (
                    format!("v1:tmdb:episode:{series}:{season}:{number}"),
                    Some(i64::try_from(episode).ok()?),
                    format!(
                        "{title} · S{season:02}E{number:02} · TMDB episode {episode}"
                    ),
                )
            }
            _ => return None,
        })
    }
}

impl PostgresCatalogRepository {
    async fn link_access(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ProgressReview,
    ) -> Result<Transaction<'_, Postgres>> {
        let library = LibraryId(request.library);
        if self.features.is_some_and(|f| !f.anime)
            || request.excluded.len() > 100
        {
            return Err(missing());
        }
        let mut tx = self.authorized(corpus, library).await?;
        let ok=sqlx::query_scalar!(r#"SELECT true AS "ok!" FROM ferrex.libraries
              WHERE id=$1 AND enabled AND private_owner_id IS NULL
                AND current_setting('ferrex.catalog_anime',true)='on'
                AND (library_type='mixed_video' OR (library_type IN ('tvshows','movies') AND anime_profile))
                AND ferrex.content_account_can_read_library($2,id) FOR SHARE"#,
                request.library,corpus.account_id()).fetch_optional(&mut *tx).await?;
        if ok != Some(true) {
            return Err(missing());
        }
        Ok(tx)
    }

    /// Return only provider coordinates. Do not hold a database transaction
    /// while the external catalog is answering.
    pub async fn progress_lookups(
        &self,
        corpus: &AuthorizedCorpus,
        request: &ProgressReview,
    ) -> Result<BTreeSet<Verify>> {
        if request.change != ProgressChange::Merge || request.confirm.is_some()
        {
            return Err(invalid());
        }
        let mut tx = self.link_access(corpus, request).await?;
        let selection = sources::resolve(&mut tx, request).await?;
        Ok(selection
            .rows
            .into_iter()
            .filter(|r| r.existing.is_none())
            .filter_map(|r| r.query)
            .collect())
    }

    pub async fn review_progress(
        &self,
        corpus: &AuthorizedCorpus,
        mut request: ProgressReview,
        proofs: BTreeMap<Verify, Verified>,
    ) -> Result<ProgressPreview> {
        let reviewer = corpus.account_id();
        let authority = [corpus.policy_revision(), corpus.corpus_revision()];
        let library = request.library;
        let mut tx = self.link_access(corpus, &request).await?;
        // Matches retitle lock order. Changes to a viewer who has no rows
        // yet also invalidate a concurrent preview.
        super::super::watch_status::carried::lock_accounts(&mut tx).await?;
        let selection = sources::resolve(&mut tx, &request).await?;
        if let Some(ticket) = request.confirm.take() {
            if !proofs.is_empty() {
                return Err(invalid());
            }
            let value=sqlx::query_scalar!("DELETE FROM ferrex.watch_link_previews
               WHERE reviewer=$1 AND library_id=$2 AND ticket=$3 AND expires>clock_timestamp() RETURNING plan",
               reviewer,library,ticket).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
            let Plan {
                request: seen,
                selection: before,
                links,
                mut impact,
                progress,
                authority: previous,
                expected,
            } = serde_json::from_value(value)?;
            if request != seen
                || before != selection
                || links.is_empty()
                || previous != authority
            {
                return Err(conflict());
            }
            let now = preview::snapshot(&mut tx, &links).await?;
            if !now.incomplete.is_empty() || now.version != progress {
                return Err(conflict());
            }
            change(&mut tx, &links, request.change, reviewer).await?;
            use crate::domain::server_changes::{Change, Target};
            let name = sqlx::query_scalar!(
                "SELECT name FROM ferrex.libraries WHERE id=$1",
                library
            )
            .fetch_one(&mut *tx)
            .await?;
            let verb = if request.change == ProgressChange::Merge {
                "Merged"
            } else {
                "Separated"
            };
            self.author.with_account(Some(reviewer)).record(&mut *tx,Change::new(
                "library.review_progress",Target::library(LibraryId(library),&name),
                format!("{verb} watch histories for {} releases in {name}",links.len())
            ).after(json!({"action":request.change,"titles":links,"viewers":impact.viewers}))).await?;
            // Check the observed result too. A recovery, event undo or
            // legacy import must never make a ticket authorize a different
            // projection than the one presented to the reviewer.
            let result = preview::snapshot(&mut tx, &links).await?;
            if !result.incomplete.is_empty() || result.outcome != expected {
                return Err(conflict());
            }
            impact.applied = true;
            impact.ticket = None;
            tx.commit().await?;
            return Ok(impact);
        }
        let mut impact = ProgressPreview {
            change: request.change,
            ticket: None,
            applied: false,
            viewers: 0,
            rows: Vec::new(),
            after: selection.after.clone(),
        };
        let exclusions =
            if let ProgressSource::Links { selected, .. } = &request.source {
                if !request.excluded.is_empty()
                    || selected.len() > 100
                    || selected.iter().collect::<BTreeSet<_>>().len()
                        != selected.len()
                    || !selected
                        .iter()
                        .all(|id| selection.rows.iter().any(|s| s.item == *id))
                {
                    return Err(invalid());
                }
                selection
                    .rows
                    .iter()
                    .map(|s| s.item)
                    .filter(|id| !selected.contains(id))
                    .collect()
            } else {
                request.excluded.iter().copied().collect::<BTreeSet<_>>()
            };
        if (!matches!(&request.source, ProgressSource::Links { .. })
            && exclusions.len() != request.excluded.len())
            || exclusions
                .iter()
                .any(|id| !selection.rows.iter().any(|r| r.item == *id))
        {
            return Err(invalid());
        }
        let mut proposals = Vec::new();
        let mut targets = HashMap::new();
        for source in &selection.rows {
            let mut row = ProgressImpact {
                item: source.item,
                name: source.name.clone(),
                additional: source
                    .existing
                    .as_ref()
                    .map(|link| link.additional.clone())
                    .unwrap_or_else(|| {
                        source.cuts.iter().map(|c| c.id).collect()
                    }),
                excluded: exclusions.contains(&source.item),
                ..Default::default()
            };
            match request.change {
                ProgressChange::Separate => {
                    if let Some(link) = &source.existing {
                        row.destination = Some(link.destination.clone());
                        if !row.excluded {
                            proposals.push(link.clone());
                        }
                    } else {
                        row.skipped = Some("Already separate".into());
                    }
                }
                ProgressChange::Merge if source.existing.is_some() => {
                    row.skipped = Some("Already merged".into())
                }
                ProgressChange::Merge => {
                    if let Some((key, id, label)) =
                        source.query.and_then(|q| q.target(proofs.get(&q)?))
                    {
                        row.destination = Some(label.clone());
                        if !row.excluded {
                            *targets.entry(key.clone()).or_insert(0usize) += 1;
                            proposals.push(Link {
                                library_id: library,
                                subject_id: source.subject,
                                item_id: source.item,
                                source_key: source.key.clone(),
                                target_key: key,
                                episode_id: id,
                                label: source.name.chars().take(1024).collect(),
                                destination: label,
                                cut_key: source.cut_key.clone(),
                                additional: row.additional.clone(),
                            });
                        }
                    } else {
                        row.skipped=Some(if source.query.is_none(){
                            "A published film or a confirmed single episode with a TMDB match is required."
                        }else{"No verified match at this episode address."}.into());
                    }
                }
            }
            impact.rows.push(row);
        }
        proposals.retain(|one| {
            if targets.get(&one.target_key).is_some_and(|n| *n > 1) {
                if let Some(row) =
                    impact.rows.iter_mut().find(|r| r.item == one.item_id)
                {
                    row.skipped = Some(
                        "Several releases point here. Include one at a time."
                            .into(),
                    );
                }
                false
            } else {
                true
            }
        });
        sqlx::query!("DELETE FROM ferrex.watch_link_previews WHERE reviewer=$1 AND library_id=$2",reviewer,library)
            .execute(&mut *tx).await?;
        if !proposals.is_empty() {
            let mut before = preview::snapshot(&mut tx, &proposals).await?;
            if !before.incomplete.is_empty() {
                // One legacy account must not strand unrelated releases.
                // No completion event is inferred during setup or review.
                proposals
                    .retain(|link| !before.incomplete.contains(&link.item_id));
                for row in &mut impact.rows {
                    if before.incomplete.contains(&row.item) {
                        row.skipped=Some("Kept separate. A viewer's older watch history is incomplete. No progress can be changed for this title yet.".into());
                        if request.change == ProgressChange::Separate {
                            row.skipped=Some("Still linked. A viewer's older watch history is incomplete. No progress can be changed for this title yet.".into());
                        }
                    }
                }
                if proposals.is_empty() {
                    tx.commit().await?;
                    return Ok(impact);
                }
                before = preview::snapshot(&mut tx, &proposals).await?;
                if !before.incomplete.is_empty() {
                    return Err(conflict());
                }
            }
            // Evaluate the real projection inside a savepoint. No estimate
            // based on titles, positions or a second counting algorithm.
            let mut trial = tx.begin().await?;
            change(&mut trial, &proposals, request.change, reviewer).await?;
            let after = preview::snapshot(&mut trial, &proposals).await?;
            trial.rollback().await?;
            if !after.incomplete.is_empty() {
                return Err(conflict());
            }
            preview::fill(&mut impact, &before, &after)?;
            let ticket = Uuid::now_v7();
            let plan = serde_json::to_value(Plan {
                request,
                selection,
                links: proposals,
                impact: impact.clone(),
                progress: before.version,
                authority,
                expected: after.outcome,
            })?;
            sqlx::query!("INSERT INTO ferrex.watch_link_previews(reviewer,library_id,ticket,expires,plan)
                 VALUES($1,$2,$3,clock_timestamp()+interval '10 minutes',$4)",reviewer,library,ticket,plan)
                 .execute(&mut *tx).await?;
            impact.ticket = Some(ticket);
        }
        tx.commit().await?;
        Ok(impact)
    }
}

async fn change(
    db: &mut PgConnection,
    links: &[Link],
    change: ProgressChange,
    reviewer: Uuid,
) -> Result<()> {
    let data = serde_json::to_value(links)?;
    let changed=match change{
        ProgressChange::Merge=>{
            let added=sqlx::query!("INSERT INTO ferrex.reviewed_watch_links
                 (library_id,subject_id,item_id,source_key,target_key,episode_id,label,destination,cut_key,additional,reviewed_by)
               SELECT p.library_id,p.subject_id,p.item_id,p.source_key,p.target_key,p.episode_id,p.label,p.destination,p.cut_key,p.additional,$2
                 FROM jsonb_to_recordset($1) p(library_id uuid,subject_id uuid,item_id uuid,source_key text,target_key text,episode_id bigint,label text,destination text,cut_key text,additional uuid[])
                WHERE NOT EXISTS(SELECT FROM ferrex.reviewed_watch_links l
                          WHERE (l.target_key=p.target_key AND l.episode_id IS DISTINCT FROM p.episode_id)
                            OR (l.episode_id=p.episode_id AND l.target_key<>p.target_key))
                  AND NOT EXISTS (SELECT FROM ferrex.episode_metadata e
                    JOIN ferrex.episode_references r ON r.id=e.episode_id
                    WHERE p.episode_id IS NOT NULL AND r.tmdb_series_id IS NOT NULL AND e.tmdb_id>0
                      AND ((ferrex.episode_watch_key(r.tmdb_series_id,NULL,r.season_number,r.episode_number)=p.target_key
                            AND e.tmdb_id<>p.episode_id) OR (e.tmdb_id=p.episode_id AND
                            ferrex.episode_watch_key(r.tmdb_series_id,NULL,r.season_number,r.episode_number)<>p.target_key)))
                ON CONFLICT DO NOTHING",data,reviewer).execute(&mut *db).await?;
            let roots=links.iter().map(|l|l.target_key.clone()).collect::<Vec<_>>();
            sqlx::query!("SELECT ferrex.refresh_watch_groups($1,NULL)",&roots).execute(&mut *db).await?;
            added
        }
        ProgressChange::Separate=>sqlx::query!("DELETE FROM ferrex.reviewed_watch_links l USING jsonb_to_recordset($1)
                  p(library_id uuid,subject_id uuid,item_id uuid,source_key text,target_key text,episode_id bigint)
                 WHERE l.library_id=p.library_id AND l.subject_id=p.subject_id AND l.item_id=p.item_id
                   AND l.source_key=p.source_key AND l.target_key=p.target_key
                   AND l.episode_id IS NOT DISTINCT FROM p.episode_id",data).execute(&mut *db).await?
    };
    if changed.rows_affected() != links.len() as u64 {
        return Err(conflict());
    }
    // Ensure transactions using an older repeatable-read snapshot retry,
    // even if this item has never had an event for that account.
    sqlx::query!(
        "UPDATE ferrex.catalog_index_watch_sequence SET sequence=sequence+1"
    )
    .execute(db)
    .await?;
    Ok(())
}
