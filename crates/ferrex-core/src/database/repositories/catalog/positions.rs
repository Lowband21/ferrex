//! Position writes bind one operation ID to its exact command. Claim the
//! receipt and advance the applicable revision in one transaction. A lost
//! response can be retried without rewinding a subsequent bookmark.
use super::*;
use crate::database::repositories::transaction_retry::{
    TransactionIsolation, retry_transaction,
};
use uuid::Uuid;

impl PostgresCatalogRepository {
    pub(super) async fn position_on(
        tx: &mut PgConnection,
        account: Uuid,
        target: ItemRef,
        edition: EditionId,
    ) -> Result<Option<SavedPosition>> {
        let row=sqlx::query!(
            "SELECT revision,manifest_revision,location FROM ferrex.catalog_positions
              WHERE account_id=$1 AND library_id=$2 AND item_id=$3 AND edition_id=$4",
            account,target.library.0,target.item.0,edition.0
        ).fetch_optional(tx).await?;
        row.map(|r| {
            Ok(SavedPosition {
                revision: r.revision,
                bookmark: Bookmark {
                    target,
                    edition,
                    manifest_revision: r.manifest_revision,
                    location: serde_json::from_value(r.location)?,
                },
            })
        })
        .transpose()
    }

    /// Each player acknowledges the revision it saw when it opened this cut,
    /// then its own successive receipts. Only the latest session with actual
    /// playback can move Resume. History still verifies the grant, exact file,
    /// and played time for both the foreground and the older session.
    pub(super) async fn solo_checkpoint(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: &PlaybackEvidence,
        manifest: &Manifest,
    ) -> Result<()> {
        let b = &command.bookmark;
        let location = serde_json::to_value(&b.location)?;
        let current=sqlx::query_scalar!(
            r#"WITH admitted AS (
                 UPDATE ferrex.catalog_leases AS l SET progress_revision=progress_revision+1
                  WHERE l.id=$1 AND l.account_id=$2 AND l.library_id=$3 AND l.item_id=$4
                    AND l.edition_id=$5 AND l.rendition_id=$6 AND l.manifest_revision=$7
                    AND l.policy_revision=$8 AND l.corpus_revision=$9 AND l.progress_revision=$10
                    AND l.playlist_station IS NULL AND l.playlist_occurrence IS NULL
                    AND l.expires_at>clock_timestamp()
                  RETURNING l.resume_rank
               ), published AS (
                 INSERT INTO ferrex.catalog_positions AS p
                      (account_id,library_id,item_id,edition_id,revision,manifest_revision,location,resume_rank)
                 SELECT $2,$3,$4,$5,1,$7,$11,resume_rank FROM admitted
                 ON CONFLICT (account_id,library_id,item_id,edition_id) DO UPDATE
                    SET revision=p.revision+1,manifest_revision=excluded.manifest_revision,
                        location=excluded.location,resume_rank=excluded.resume_rank,updated_at=clock_timestamp()
                  WHERE p.resume_rank<=excluded.resume_rank
                 RETURNING item_id
               )
               SELECT EXISTS (SELECT FROM published) AS "current!" FROM admitted"#,
            evidence.lease,corpus.account_id(),b.target.library.0,b.target.item.0,b.edition.0,
            command.rendition.0,b.manifest_revision,corpus.policy_revision(),corpus.corpus_revision(),
            command.expected_revision,location
        ).fetch_optional(&mut *tx).await?.ok_or_else(conflict)?;
        Self::record_history(tx, corpus, command, evidence, manifest, current)
            .await
    }

    pub async fn save_position(
        &self,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
    ) -> Result<PositionReceipt> {
        self.save_playback(corpus, command, None).await
    }

    pub async fn save_playback(
        &self,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: Option<&PlaybackEvidence>,
    ) -> Result<PositionReceipt> {
        self.save_screen(corpus, command, evidence, None).await
    }

    pub async fn save_screen(
        &self,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        evidence: Option<&PlaybackEvidence>,
        seat: Option<PlaylistSeat>,
    ) -> Result<PositionReceipt> {
        if command.operation_id.is_nil()
            || command.expected_revision < 0
            || command.expected_revision == i64::MAX
        {
            return Err(invalid());
        }
        retry_transaction(
            &self.pool,
            TransactionIsolation::RepeatableRead,
            "catalog_position_retry",
            |tx| {
                let corpus = corpus.clone();
                let command = command.clone();
                let features = self.features;
                let evidence = evidence.cloned();
                Box::pin(async move {
                    Self::save_on(
                        tx,
                        &corpus,
                        &command,
                        features,
                        evidence.as_ref(),
                        seat,
                    )
                    .await
                })
            },
        )
        .await
    }

    pub(super) async fn save_on(
        tx: &mut PgConnection,
        corpus: &AuthorizedCorpus,
        command: &SavePosition,
        features: Option<CatalogFeatures>,
        evidence: Option<&PlaybackEvidence>,
        seat: Option<PlaylistSeat>,
    ) -> Result<PositionReceipt> {
        let account = corpus.account_id();
        let bookmark = &command.bookmark;
        let target = bookmark.target;
        let edition = bookmark.edition;
        Self::ensure_current(tx, corpus, target.library, features).await?;
        // A catalog edition (not a film ticket) must still exist and be
        // visible, even to retrieve a prior receipt.
        let revision=sqlx::query_scalar!(
            "SELECT e.revision FROM ferrex.catalog_editions e
                JOIN ferrex.libraries l ON l.id=e.library_id AND l.enabled
              WHERE e.library_id=$1 AND e.item_id=$2 AND e.id=$3 FOR SHARE OF e,l",
            target.library.0,target.item.0,edition.0
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        let operation_id = command.operation_id;
        let request = if let Some(event) = evidence {
            serde_json::json!({"command":command,"evidence":event})
        } else {
            serde_json::to_value(command)?
        };
        let next = command.expected_revision + 1;
        let claimed=sqlx::query!(
            "INSERT INTO ferrex.catalog_position_receipts(account_id,operation_id,library_id,request,revision)
                VALUES($1,$2,$3,$4,$5) ON CONFLICT(account_id,operation_id) DO NOTHING",
            account,operation_id,target.library.0,request,next
        ).execute(&mut *tx).await?.rows_affected();
        if claimed == 0 {
            let revision=sqlx::query_scalar!(
                "SELECT revision FROM ferrex.catalog_position_receipts
                  WHERE account_id=$1 AND operation_id=$2 AND library_id=$3 AND request=$4",
                account,operation_id,target.library.0,request
            ).fetch_optional(tx).await?.ok_or_else(conflict)?;
            return Ok(PositionReceipt {
                operation_id,
                revision,
            });
        }
        if revision != bookmark.manifest_revision {
            return Err(conflict());
        }
        let (manifest, delivery) =
            Self::manifest_on(tx, target, edition, command.rendition).await?;
        if delivery != Delivery::CatalogResource
            || manifest.resolve(bookmark).is_none()
        {
            return Err(invalid());
        }
        if matches!(
            manifest.kind,
            ItemKind::Recording | ItemKind::Episode | ItemKind::Movie
        ) && let Some(event) = evidence
            && Self::playlist_sample(
                tx, corpus, command, event, &manifest, seat,
            )
            .await?
        {
            return Ok(PositionReceipt {
                operation_id,
                revision: next,
            });
        }
        let location = serde_json::to_value(&bookmark.location)?;
        let changed = if command.expected_revision == 0 {
            sqlx::query!(
                "INSERT INTO ferrex.catalog_positions(account_id,library_id,item_id,edition_id,revision,manifest_revision,location)
                 VALUES($1,$2,$3,$4,1,$5,$6) ON CONFLICT DO NOTHING",
                account,target.library.0,target.item.0,edition.0,revision,location
            ).execute(&mut *tx).await?
        } else {
            sqlx::query!(
                "UPDATE ferrex.catalog_positions SET revision=revision+1,manifest_revision=$5,
                        location=$6,updated_at=now(),resume_rank=nextval('ferrex.catalog_resume_sequence')
                  WHERE account_id=$1 AND library_id=$2 AND item_id=$3 AND edition_id=$4 AND revision=$7",
                account,target.library.0,target.item.0,edition.0,revision,location,command.expected_revision
            ).execute(&mut *tx).await?
        };
        if changed.rows_affected() != 1 {
            return Err(conflict());
        }
        if let Some(event) = evidence {
            Self::history_on(tx, corpus, command, event, &manifest).await?;
        }
        Ok(PositionReceipt {
            operation_id,
            revision: next,
        })
    }
}
