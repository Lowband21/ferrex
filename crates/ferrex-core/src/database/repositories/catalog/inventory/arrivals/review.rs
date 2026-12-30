//! The scan owns placement. A reviewer records a revocable instruction
//! against one version of the evidence. Reprobe before applying it.
use super::*;
use crate::domain::server_changes::{Change, Target};

impl PostgresCatalogRepository {
    pub(in crate::database::repositories::catalog::inventory) async fn review_arrivals(
        &self,
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        request: &ReviewLocalRequest,
        name: &str,
        has_moves: bool,
    ) -> Result<LocalReviewPage> {
        let library = request.library;
        let mut page = LocalReviewPage {
            library,
            has_moves,
            moves: vec![],
            has_repairs: false,
            repairs: vec![],
            entries: vec![],
            automatic_filter: false,
            next: None,
            applied: false,
            source: None,
            suggestions: vec![],
            choices: vec![],
            tmdb_issue: None,
        };
        match &request.action {
            ReviewLocal::Moves { query, after } => {
                if query.len() > 256 || query.chars().any(char::is_control) {
                    return Err(invalid());
                }
                let rows=sqlx::query!(r#"SELECT asset_id AS "id!",revision AS "revision!",
                    preview AS "preview!",decision AS "decision?"
                    FROM ferrex.catalog_audio_move_requests
                    WHERE library_id=$1 AND ($2::uuid IS NULL OR asset_id>$2)
                      AND ($3::text='' OR strpos(lower(preview->>'incoming'),lower($3))>0
                        OR EXISTS(SELECT FROM jsonb_array_elements(preview->'earlier') e
                            WHERE strpos(lower(e->>'label'),lower($3))>0))
                    ORDER BY asset_id LIMIT 13"#,library,after.as_ref(),query.trim()
                ).fetch_all(&mut *tx).await?;
                page.next = (rows.len() > 12).then(|| rows[11].id);
                for row in rows.into_iter().take(12) {
                    page.moves.push(AudioMove {
                        target: ReviewVersion {
                            id: row.id,
                            revision: row.revision,
                        },
                        preview: serde_json::from_value(row.preview)?,
                        decision: row
                            .decision
                            .map(serde_json::from_value)
                            .transpose()?,
                    });
                }
            }
            ReviewLocal::DecideMove { target, decision } => {
                if target.id.is_nil() || target.revision <= 0 {
                    return Err(invalid());
                }
                let row=sqlx::query!(r#"SELECT m.preview AS "preview!",s.generation FROM ferrex.catalog_audio_arrivals m
                     JOIN ferrex.catalog_assets a ON a.library_id=m.library_id AND a.id=m.asset_id
                     JOIN ferrex.catalog_scans s ON s.library_id=m.library_id
                     WHERE m.library_id=$1 AND m.asset_id=$2 AND m.revision=$3 AND m.preview IS NOT NULL
                       AND a.issue='audio_arrival' AND NOT a.available AND a.missing_since IS NULL
                     FOR UPDATE OF m FOR SHARE OF s"#,library,target.id,target.revision
                ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                let preview: MovePreview = serde_json::from_value(row.preview)?;
                if let MoveDecision::Retain(item) = decision
                    && !preview
                        .earlier
                        .iter()
                        .any(|old| old.selectable && old.item == *item)
                {
                    return Err(invalid());
                }
                let choice = (!matches!(decision, MoveDecision::Clear))
                    .then_some(decision);
                let value = choice.map(serde_json::to_value).transpose()?;
                let revision=sqlx::query_scalar!(
                    "UPDATE ferrex.catalog_audio_arrivals SET decision=$4,decision_generation=$5,revision=revision+1
                     WHERE library_id=$1 AND asset_id=$2 AND revision=$3 RETURNING revision",
                    library,target.id,target.revision,value.as_ref(),choice.map(|_|row.generation)
                ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
                self.author.with_account(Some(corpus.account_id())).record(&mut *tx,
                    Change::new("library.review",Target::library(LibraryId(library),name),
                        format!("Reviewed a possible recording move in {name}"))
                    .after(serde_json::json!({"proposal":target.id,"choice":decision}))).await?;
                page.moves.push(AudioMove {
                    target: ReviewVersion {
                        id: target.id,
                        revision,
                    },
                    preview,
                    decision: choice.cloned(),
                });
                page.applied = true;
            }
            _ => return Err(invalid()),
        }
        Ok(page)
    }
}
