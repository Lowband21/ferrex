//! A single active-claim projection for every admission and controller read.
//! Historical uncertainty is retained; only positive retirement releases it.
use super::*;

impl PostgresCompanionRepository {
    pub(in super::super) async fn active_execution_blocker_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
    ) -> Result<Option<PlaybackBlocker>> {
        let row = sqlx::query("SELECT id,incarnation,receiver_client_device_id,document FROM companion_active_execution_claims WHERE owner_id=$1 AND (incarnation=$2 OR receiver_client_device_id=$3) ORDER BY id LIMIT 1")
            .bind(owner).bind(receiver.incarnation).bind(receiver.client_device_id)
            .fetch_optional(&mut **tx).await?;
        let Some(row) = row else { return Ok(None) };
        let incarnation: Uuid = row.try_get("incarnation")?;
        let document: Value = row.try_get("document")?;
        let sequence = document
            .pointer("/receipt/sequence")
            .and_then(Value::as_u64)
            .ok_or(CompanionError::Conflict("blocker_receipt_unavailable"))?;
        let recovery = if incarnation != receiver.incarnation {
            PlaybackRecoveryAction::ChooseFreshPlayback
        } else if document
            .pointer("/receipt/destination_incarnation")
            .and_then(Value::as_str)
            == Some(incarnation.to_string().as_str())
        {
            PlaybackRecoveryAction::WaitForDestinationClosure
        } else {
            PlaybackRecoveryAction::WaitForSourceClosure
        };
        Ok(Some(PlaybackBlocker {
            operation_id: Some(row.try_get("id")?),
            expected_sequence: Some(sequence),
            client_device_id: row.try_get("receiver_client_device_id")?,
            incarnation: Some(incarnation),
            recovery_actions: vec![recovery],
        }))
    }

    pub(in super::super) async fn has_active_execution(
        tx: &mut Tx<'_>,
        owner: Uuid,
        incarnation: Uuid,
    ) -> Result<bool> {
        let receiver = Self::receiver(tx, owner, incarnation).await?;
        Ok(Self::active_execution_blocker_on(tx, owner, &receiver)
            .await?
            .is_some())
    }

    pub(in super::super) async fn connected_operation_counts(
        tx: &mut Tx<'_>,
        owner: Uuid,
    ) -> Result<(i64, i64)> {
        Ok(sqlx::query_as("SELECT (SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1),(SELECT count(*) FROM companion_active_execution_claims WHERE owner_id=$1)")
            .bind(owner).fetch_one(&mut **tx).await?)
    }
}
