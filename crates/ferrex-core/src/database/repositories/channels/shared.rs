//! Published channels have a single optional bookmark, separate from all
//! account sessions. Plan from a snapshot, let Sync Play check the exact file
//! for its audience, then compare and swap the occurrence. Planning a tune
//! never advances playback, grants a ticket or earns a watch.
use super::*;
pub use crate::application::channels::shared_run::SharedChannelChange;
use crate::application::channels::shared_run::{Run, Selection};
use crate::{
    api::types::sharing::ChannelProgress,
    database::repositories::watch_status::programme_identities_on,
    domain::content_access::AuthorizedCorpus,
};
mod snapshot;
pub(super) use snapshot::{SharedSnapshot, snapshot_on};

/// Set internally at ordinary viewing Begin. The client never chooses the
/// history policy, the group occurrence, or the channel to checkpoint.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChannelScreen {
    pub channel: Uuid,
    /// Server-only room identity. Absent on shared and presenter deliveries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_room: Option<Uuid>,
    pub occurrence: Uuid,
    pub shared: bool,
    pub record_history: bool,
}

#[derive(Debug)]
pub struct SharedChannelPlan {
    pub current: Option<ChannelProgramme>,
    pub position_ms: u64,
    pub previous: bool,
    pub next: bool,
    channel: Uuid,
    sharing_revision: i64,
    revision: String,
    expected: Option<Uuid>,
    replacement: Option<Value>,
}

pub(super) async fn shares_progress_on(
    tx: &mut Transaction<'_, Postgres>,
    channel: Uuid,
) -> Result<bool> {
    sqlx::query_scalar!("SELECT shared_progress FROM channels WHERE id=$1 AND published_by IS NULL",channel)
        .fetch_optional(&mut **tx).await?.ok_or_else(not_found)
}

impl PostgresChannelRepository {
    pub async fn channel_progress_for(
        &self,
        viewer: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<ChannelProgress> {
        Ok(self.channel_playback_policy_for(viewer, id).await?.1)
    }

    pub async fn channel_playback_policy_for(
        &self,
        viewer: &AuthorizedCorpus,
        id: Uuid,
    ) -> Result<(
        crate::api::types::sharing::SharingVisibility,
        ChannelProgress,
    )> {
        let mut tx = self.source_transaction().await?;
        if self
            .authorized_channel_ids_in_transaction(&mut tx, viewer, &[id])
            .await?
            .is_empty()
        {
            return Err(not_found());
        }
        let access = Self::audience_on(&mut tx, viewer.account_id(), &[id])
            .await?
            .remove(&id)
            .ok_or_else(not_found)?;
        tx.commit().await?;
        Ok((
            access.visibility,
            access.channel_progress.ok_or_else(not_found)?,
        ))
    }

    pub async fn plan_shared_channel(
        &self,
        viewer: &AuthorizedCorpus,
        id: Uuid,
        change: SharedChannelChange,
    ) -> Result<SharedChannelPlan> {
        use SharedChannelChange::*;
        let mut tx = self.source_transaction().await?;
        if self
            .authorized_channel_ids_in_transaction(&mut tx, viewer, &[id])
            .await?
            .is_empty()
        {
            return Err(not_found());
        }
        // Only the clean publication is programming input. In particular an
        // author's ordinary resume offsets and personal cursors never seed it.
        let row = sqlx::query!(
            "SELECT viewer_template,sharing_revision,shared_run,shared_position_ms FROM channels
             WHERE id=$1 AND published_by IS NULL AND shared_progress AND document #>> '{definition,archived}'='false'",id
        ).fetch_optional(&mut *tx).await?.ok_or_else(not_found)?;
        let template = row.viewer_template.ok_or_else(not_found)?;
        let revision = template["definition"]["revision"]
            .as_u64()
            .ok_or_else(not_found)?;
        let stored = row
            .shared_run
            .map(serde_json::from_value::<Run>)
            .transpose()?;
        let expected = stored.as_ref().map(|s| s.occurrence);
        let mut run = stored.unwrap_or_else(|| Run::new(revision));
        let personal = template["kind"] == "personal";
        let moved = run
            .select(change, revision, personal)
            .map_err(contract_error)?;
        let mut replace = expected.is_none() || moved;
        let title = if personal {
            let definition: PersonalChannelDefinitionV2 =
                serde_json::from_value(template["definition"].clone())?;
            if run.index >= run.items.len() && !matches!(change, Current(_)) {
                let (sources, _) = personal_source::resolve_sources_on(
                    self,
                    &mut tx,
                    viewer,
                    &definition.sources,
                    personal_source::SourceRead::Shared,
                )
                .await?;
                run.extend(&definition, sources).map_err(contract_error)?;
                replace = true;
            }
            definition.title
        } else {
            let definition: ChannelDefinition =
                serde_json::from_value(template["definition"].clone())?;
            run.fill_lineup(&definition);
            definition.preview.request.title
        };
        if replace {
            run.occurrence = Uuid::now_v7();
        }
        let mut current = None;
        if let Some(item) = run.items.get(run.index) {
            let identities =
                programme_identities_on(&mut tx, viewer, &[item.media]).await?;
            let (key, _) = identities.get(&item.media).ok_or_else(not_found)?;
            if item.identity.is_some_and(|expected| expected != *key) {
                return Err(not_found());
            }
            current = Some(ChannelProgramme {
                title,
                revision,
                media_id: item.media,
                occurrence_id: run.occurrence,
                record_history: item.record_history,
            });
        }
        tx.commit().await?;
        Ok(SharedChannelPlan {
            current,
            position_ms: if replace {
                0
            } else {
                row.shared_position_ms as u64
            },
            previous: run.index > 0,
            next: personal || run.index + 1 < run.items.len(),
            channel: id,
            sharing_revision: row.sharing_revision,
            revision: revision.to_string(),
            expected,
            replacement: replace
                .then(|| serde_json::to_value(run))
                .transpose()?,
        })
    }

    /// A late EOF, simultaneous Next or an edit during file resolution may
    /// never advance the newly selected title. Re-read on a losing Start.
    pub async fn commit_shared_channel(
        &self,
        plan: &SharedChannelPlan,
    ) -> Result<bool> {
        let Some(replacement) = &plan.replacement else {
            return Ok(true);
        };
        let result = sqlx::query!(
            "UPDATE channels SET shared_run=$2,shared_position_ms=0 WHERE id=$1 AND published_by IS NULL
             AND shared_progress AND sharing_revision=$3 AND document #>> '{definition,revision}'=$4
             AND document #>> '{definition,archived}'='false'
             AND (shared_run->>'occurrence')::uuid IS NOT DISTINCT FROM $5",
             plan.channel,replacement,plan.sharing_revision,plan.revision,plan.expected
        ).execute(&self.pool).await?;
        Ok(result.rows_affected() == 1)
    }
}
