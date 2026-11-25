//! A single active-claim projection for every admission and controller read.
//! Historical uncertainty is retained; only positive retirement releases it.
use super::*;

impl PostgresCompanionRepository {
    pub(in super::super) async fn active_execution_blocker_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        receiver: &ReceiverRow,
    ) -> Result<Option<PlaybackBlocker>> {
        let row = sqlx::query!("SELECT id AS \"id!\",incarnation AS \"incarnation!\",receiver_client_device_id,receiver_device_session_id,document AS \"document!\" FROM companion_active_execution_claims WHERE owner_id=$1 AND (incarnation=$2 OR receiver_client_device_id=$3) ORDER BY id LIMIT 1",
            owner, receiver.incarnation, receiver.client_device_id)
            .fetch_optional(&mut **tx).await?;
        let Some(row) = row else { return Ok(None) };
        let incarnation: Uuid = row.incarnation;
        let document: Value = row.document;
        let sequence = document
            .pointer("/receipt/sequence")
            .and_then(Value::as_u64)
            .ok_or(CompanionError::Conflict("blocker_receipt_unavailable"))?;
        let previous = Self::receiver(tx, owner, incarnation).await?;
        let separate = row.receiver_device_session_id
            == Some(previous.device_session_id)
            && Self::can_start_separately_on(tx, owner, receiver, &previous)
                .await?;
        let recovery = if separate {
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
            operation_id: Some(row.id),
            expected_sequence: Some(sequence),
            client_device_id: row.receiver_client_device_id,
            incarnation: Some(incarnation),
            recovery_actions: vec![recovery],
        }))
    }

    /// Eligibility for a new authorized start, never permission to read or resume
    /// an old operation. Stable account/device identity plus explicit consent
    /// permits retiring a stale enrollment's authority; a live other enrollment
    /// remains protected. Reads and mutation admission use exactly these facts.
    pub(in super::super) async fn can_start_separately_on(
        tx: &mut Tx<'_>,
        owner: Uuid,
        current: &ReceiverRow,
        previous: &ReceiverRow,
    ) -> Result<bool> {
        if current.incarnation == previous.incarnation
            || current.client_device_id != previous.client_device_id
            || Self::presence(tx, owner, current).await?.state
                != PresenceState::Fresh
        {
            return Ok(false);
        }
        if current.device_session_id == previous.device_session_id {
            if previous.is_current {
                return Ok(false);
            }
        } else if Self::presence(tx, owner, previous).await?.state
            == PresenceState::Fresh
        {
            return Ok(false);
        }
        let snapshot =
            match Self::snapshot_on(tx, owner, current.incarnation).await {
                Ok(snapshot) => snapshot,
                Err(CompanionError::NotFound | CompanionError::Conflict(_)) => {
                    return Ok(false);
                }
                Err(error) => return Err(error),
            };
        if snapshot.context.is_some() || snapshot.state != RuntimeState::Idle {
            return Ok(false);
        }
        Ok(sqlx::query_scalar!("SELECT EXISTS(SELECT 1 FROM companion_receiver_executors WHERE owner_id=$1 AND incarnation=$2) AND NOT EXISTS(SELECT 1 FROM companion_active_execution_claims WHERE owner_id=$1 AND incarnation=$2) AS \"allowed!\"",
            owner, current.incarnation).fetch_one(&mut **tx).await?)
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
        let row = sqlx::query!("SELECT (SELECT count(*) FROM companion_connected_operations WHERE owner_id=$1) AS \"operations!\",(SELECT count(*) FROM companion_active_execution_claims WHERE owner_id=$1) AS \"active!\"",
            owner).fetch_one(&mut **tx).await?;
        Ok((row.operations, row.active))
    }
}
