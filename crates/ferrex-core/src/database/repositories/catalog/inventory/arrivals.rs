//! A file without the prior file key can be a new copy of any of
//! several releases. Hold it outside the playable graph until enumeration
//! finishes. Only the prior physical asset can carry its placements forward.
use super::*;
use crate::domain::scan::catalog::{LocalFields, MediaTools, path};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

mod evidence;
mod review;

struct Earlier {
    prior: Previous,
    revision: i64,
    agrees: bool,
    selectable: bool,
    missing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Here,
    Gone,
    Offline,
    Retired,
}

async fn location(
    root: &Path,
    relative: &Path,
    source: &CatalogSource,
    visited: &HashSet<PathBuf>,
) -> Status {
    // Never probe an old directory that the administrator removed.
    if !source.roots.iter().any(|p| p == root) {
        return Status::Retired;
    }
    if !path::safe_relative(relative)
        || !tokio::fs::canonicalize(root).await.is_ok_and(|r| r == root)
    {
        return Status::Offline;
    }
    let mut cursor = root.to_owned();
    for component in relative.components() {
        cursor.push(component);
        match tokio::fs::symlink_metadata(&cursor).await {
            Ok(entry) if entry.file_type().is_symlink() => {
                return Status::Offline;
            }
            Ok(_) => {}
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && visited.contains(root) =>
            {
                return Status::Gone;
            }
            Err(_) => return Status::Offline,
        }
    }
    Status::Here
}

impl PostgresCatalogRepository {
    pub(super) async fn possible_move(
        tx: &mut PgConnection,
        run: &Inventory,
        result: &Inspection,
    ) -> Result<bool> {
        let Some(digest) = result
            .streams
            .as_ref()
            .filter(|f| f.content == Content::Audio)
            .and_then(|f| f.notes.audio_digest.as_deref())
        else {
            return Ok(false);
        };
        // Exclude anything seen in this generation. Importing a new
        // collection with many identical intros must not build a cross join.
        Ok(sqlx::query_scalar!(r#"SELECT EXISTS(
             SELECT FROM ferrex.catalog_assets a
             JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
             WHERE a.library_id=$1 AND a.probe_version=2 AND a.content='audio'
               AND a.probe_notes ? 'audio_digest' AND a.probe_notes->>'audio_digest'=$2
               AND a.seen_generation<$3
           ) AS "pending!""#,run.library.0,digest,run.generation
        ).fetch_one(tx).await?)
    }

    pub(crate) async fn arrival_batch(
        &self,
        run: &Inventory,
        after: Option<AssetId>,
    ) -> Result<Vec<(AssetId, Candidate)>> {
        let rows=sqlx::query!(
            "SELECT m.asset_id,m.candidate FROM ferrex.catalog_audio_arrivals m
             JOIN ferrex.catalog_assets a ON a.library_id=m.library_id AND a.id=m.asset_id
             WHERE m.library_id=$1 AND m.asset_id>$2 AND a.seen_generation=$3
               AND a.issue='audio_arrival' AND NOT a.available
             ORDER BY m.asset_id LIMIT 32",
             run.library.0,after.map_or(Uuid::nil(),|id|id.0),run.generation
        ).fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|r| {
                Ok((AssetId(r.asset_id), serde_json::from_value(r.candidate)?))
            })
            .collect()
    }

    pub(crate) async fn reconcile_arrival(
        &self,
        run: &Inventory,
        arrival: (AssetId, Candidate),
        source: &CatalogSource,
        visited: &HashSet<PathBuf>,
        tools: &MediaTools,
        report: &mut ScanReport,
    ) -> Result<()> {
        let library = run.library.0;
        let (asset, candidate) = arrival;
        if candidate.family != LibraryFamily::Music
            || !source.roots.contains(&candidate.root)
            || !path::safe_relative(&candidate.relative)
        {
            return Err(conflict());
        }
        let staged = self
            .previous(run, &candidate)
            .await?
            .filter(|p| {
                p.arrival
                    && p.id == asset
                    && !p.curated
                    && !p.available
                    && p.item.is_none()
                    && p.observed == candidate.observed
                    && p.root == candidate.root
                    && p.relative == candidate.relative
            })
            .ok_or_else(conflict)?;
        // Reopen the metadata with the bounded probe result saved earlier
        // in this walk. resolve checks the file stamp before returning.
        let mut fresh = staged.facts.clone().ok_or_else(conflict)?;
        // Staged arrivals have no published slot to retain yet.
        fresh.notes.embedded_cover = None;
        let result = candidate.resolve(tools, Some(fresh)).await?;
        let candidate = &result.candidate;
        let facts = result.streams.as_ref().ok_or_else(conflict)?;
        let digest =
            facts.notes.audio_digest.as_deref().ok_or_else(conflict)?;
        let fields = result
            .item
            .as_ref()
            .filter(|i| !i.metadata_invalid && i.kind == ItemKind::Recording)
            .map(|i| &i.fields);
        let earlier=sqlx::query!(
            r#"SELECT a.id,a.revision,a.root_path,a.relative_path,b.item_id,
                r.revision AS "source_version?",r.evidence AS "evidence?"
             FROM ferrex.catalog_assets a
             JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
             LEFT JOIN ferrex.catalog_review_sources r ON r.library_id=b.library_id AND r.item_id=b.item_id
             WHERE a.library_id=$1 AND a.probe_version=2 AND a.content='audio'
               AND a.probe_notes ? 'audio_digest' AND a.probe_notes->>'audio_digest'=$2
               AND a.seen_generation<$3 ORDER BY a.id LIMIT 33"#,library,digest,run.generation
        ).fetch_all(&self.pool).await?;
        let multiple=sqlx::query_scalar!(r#"SELECT EXISTS(
            SELECT FROM ferrex.catalog_assets a
            WHERE a.library_id=$1 AND a.probe_version=2 AND a.content='audio'
              AND a.probe_notes ? 'audio_digest' AND a.probe_notes->>'audio_digest'=$2
              AND a.seen_generation=$3 AND a.id<>$4
            ) AS "multiple!""#,library,digest,run.generation,asset.0
        ).fetch_one(&self.pool).await?;
        let overflow = earlier.len() > 32;
        let folder = |root: &Path| source.roots.iter().position(|p| p == root);
        let mut preview = MovePreview {
            incoming: evidence::label(
                &candidate.relative,
                folder(&candidate.root),
                fields,
                facts,
            ),
            earlier: vec![],
            reason: MoveReason::Release,
        };
        let mut proof = Sha256::new();
        proof.update(serde_json::to_vec(&(
            asset.0, candidate, digest, fields, multiple, overflow,
        ))?);
        let mut options = vec![];
        let mut offline = false;
        for old in earlier.into_iter().take(32) {
            let mut lookup = candidate.clone();
            lookup.root = old.root_path.into();
            lookup.relative = old.relative_path.into();
            lookup.observed.file_key = None;
            let prior = self
                .previous(run, &lookup)
                .await?
                .filter(|p| {
                    p.id.0 == old.id && p.item == Some(ItemId(old.item_id))
                })
                .ok_or_else(conflict)?;
            let status =
                location(&prior.root, &prior.relative, source, visited).await;
            if status == Status::Here {
                continue;
            }
            let old_facts = prior.facts.as_ref().ok_or_else(conflict)?;
            let scanned: Option<LocalFields> =
                old.evidence.map(serde_json::from_value).transpose()?;
            let missing = status == Status::Gone;
            offline |= !missing;
            let selectable = (missing || status == Status::Retired)
                && fields.is_some()
                && !prior.pending
                && !prior.curated
                && old_facts.same_audio(facts);
            let agrees = selectable
                && missing
                && scanned.as_ref().zip(fields).is_some_and(|(a, b)| {
                    evidence::agrees(a, old_facts, b, facts)
                });
            proof.update(serde_json::to_vec(&(
                old.id,
                old.revision,
                old.item_id,
                old.source_version,
                prior.metadata_key.as_deref(),
                missing,
                selectable,
            ))?);
            preview.earlier.push(EarlierRecording {
                item: old.item_id,
                selectable,
                label: evidence::label(
                    &prior.relative,
                    folder(&prior.root),
                    scanned.as_ref(),
                    old_facts,
                ),
            });
            options.push(Earlier {
                prior,
                revision: old.revision,
                agrees,
                selectable,
                missing,
            });
        }
        preview.reason = if overflow {
            MoveReason::Overflow
        } else if offline {
            MoveReason::Unavailable
        } else if multiple || options.len() > 1 {
            MoveReason::Several
        } else if options.first().is_some_and(|o| !o.selectable) {
            MoveReason::Incomplete
        } else {
            MoveReason::Release
        };
        let separate = preview.earlier.is_empty() && !overflow;
        let preview = serde_json::to_value(&preview)?;
        proof.update(serde_json::to_vec(&preview)?);
        let key = format!("{:x}", proof.finalize());

        // Any choice is scoped to this arrival and the entire set of
        // possible predecessors. A reviewer may have changed it mid-walk.
        let mut tx = self.current_scan(run).await?;
        let held=sqlx::query!("SELECT m.evidence_key,m.decision,m.decision_generation FROM ferrex.catalog_audio_arrivals m
            JOIN ferrex.catalog_assets a ON a.library_id=m.library_id AND a.id=m.asset_id
            WHERE m.library_id=$1 AND m.asset_id=$2 AND a.seen_generation=$3 AND a.issue='audio_arrival'
              AND a.root_path=$4 AND a.relative_path=$5 AND NOT a.available
              AND a.probe_notes->>'audio_digest'=$6
              AND NOT EXISTS(SELECT FROM ferrex.catalog_parts p WHERE p.library_id=m.library_id AND p.asset_id=m.asset_id)
            FOR UPDATE OF m,a",library,asset.0,run.generation,text(&candidate.root)?,text(&candidate.relative)?,digest
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        let decision: Option<MoveDecision> = held
            .decision
            .filter(|_| {
                held.decision_generation
                    .is_some_and(|generation| generation < run.generation)
                    && held.evidence_key.as_deref() == Some(key.as_str())
            })
            .map(serde_json::from_value)
            .transpose()?;
        let auto = held.evidence_key.is_none()
            && !multiple
            && !overflow
            && options.len() == 1
            && options[0].agrees;
        let selected=options.into_iter().find(|old|{
            auto || (old.selectable && matches!(decision,Some(MoveDecision::Retain(id)) if old.prior.item==Some(ItemId(id))))
        });
        if let Some(old) = selected {
            let prior = old.prior;
            let item = prior.item.ok_or_else(conflict)?;
            // Check both endpoints again after the last awaited lookup.
            // No probing or artwork reads take place under these locks.
            let expected = if old.missing {
                Status::Gone
            } else {
                Status::Retired
            };
            let current = tokio::time::timeout(Duration::from_secs(3), async {
                location(&prior.root, &prior.relative, source, visited).await
                    == expected
                    && path::observe(&candidate.root, &candidate.relative)
                        .await
                        .is_ok_and(|stamp| stamp == candidate.observed)
            })
            .await;
            if !matches!(current, Ok(true)) {
                return Err(conflict());
            }
            sqlx::query!("SELECT a.id FROM ferrex.catalog_assets a
                JOIN ferrex.catalog_local_bindings b ON b.library_id=a.library_id AND b.asset_id=a.id
                WHERE a.library_id=$1 AND a.id=$2 AND b.item_id=$3 AND a.revision=$4 AND a.seen_generation<$5
                  AND a.root_path=$6 AND a.relative_path=$7 AND a.probe_notes->>'audio_digest'=$8
                  AND b.metadata_key=$9 AND a.issue IS DISTINCT FROM 'replacement_pending'
                FOR UPDATE OF a,b",library,prior.id.0,item.0,old.revision,run.generation,
                text(&prior.root)?,text(&prior.relative)?,digest,prior.metadata_key.as_deref()
            ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
            sqlx::query!("DELETE FROM ferrex.catalog_assets WHERE library_id=$1 AND id=$2",
                library,asset.0).execute(&mut *tx).await?;
            return self
                .admit_on(
                    tx,
                    run,
                    Inspected {
                        previous: Some(prior),
                        result,
                        changed: true,
                    },
                    report,
                    None,
                    true,
                )
                .await;
        }
        if separate || matches!(decision, Some(MoveDecision::Separate)) {
            return self
                .admit_on(
                    tx,
                    run,
                    Inspected {
                        previous: Some(staged),
                        result,
                        changed: false,
                    },
                    report,
                    None,
                    true,
                )
                .await;
        }
        sqlx::query!("UPDATE ferrex.catalog_audio_arrivals SET evidence_key=$3,preview=$4,decision=NULL,decision_generation=NULL,
              revision=revision+1 WHERE library_id=$1 AND asset_id=$2 AND evidence_key IS DISTINCT FROM $3",
              library,asset.0,key,preview).execute(&mut *tx).await?;
        tx.commit().await?;
        report.awaiting_review += 1;
        Ok(())
    }
}
