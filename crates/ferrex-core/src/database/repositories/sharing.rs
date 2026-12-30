//! Audience and channel progress are edited under one revision. Library
//! access, private sessions and the author's right to edit stay independent.
use crate::{
    api::types::sharing::*,
    domain::users::rbac::{UserPermissions, permissions::USERS_SHARE_WITH},
    error::{MediaError, Result},
};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

#[derive(Debug)]
pub struct SharingRepository {
    pool: PgPool,
    account: Uuid,
    can_share: bool,
}

fn missing() -> MediaError {
    MediaError::NotFound("Sharing settings unavailable".into())
}

pub(super) fn visibility(value: &str) -> Result<SharingVisibility> {
    match value {
        "private" => Ok(SharingVisibility::Private),
        "public" => Ok(SharingVisibility::Public),
        "shared" => Ok(SharingVisibility::Shared),
        _ => Err(missing()),
    }
}

impl SharingRepository {
    pub fn new(pool: &PgPool, permissions: &UserPermissions) -> Self {
        Self {
            pool: pool.clone(),
            account: permissions.user_id,
            can_share: permissions.allows(USERS_SHARE_WITH),
        }
    }

    pub async fn users(&self) -> Result<Vec<SharingUser>> {
        if !self.can_share {
            return Err(missing());
        }
        Ok(sqlx::query_as!(
            SharingUser,
            r#"SELECT id, display_name, username::text AS "username!"
               FROM users WHERE is_active AND id<>$1
               ORDER BY lower(display_name), username, id"#,
            self.account
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub(super) fn settings(
        &self,
        visibility: &str,
        revision: i64,
        is_owner: bool,
        recipients: Vec<Uuid>,
    ) -> Result<SharingSettings> {
        let visibility = self::visibility(visibility)?;
        let can_share_with_users = is_owner && self.can_share;
        Ok(SharingSettings {
            record_listens: None,
            music_assistant: None,
            channel_progress: None,
            visibility,
            revision: revision.try_into().map_err(|_| missing())?,
            is_owner,
            can_share_with_users,
            shared_user_ids: if can_share_with_users
                && visibility == SharingVisibility::Shared
            {
                recipients
            } else {
                Vec::new()
            },
        })
    }

    /// Called after the owner's row is locked. Validate the entire selection
    /// before replacing any grants. A failed request never partially applies.
    pub(super) async fn validate(
        &self,
        connection: &mut PgConnection,
        revision: i64,
        request: &SetVisibilityRequest,
    ) -> Result<()> {
        if u64::try_from(revision).ok() != Some(request.expected_revision) {
            return Err(MediaError::Conflict(
                "Sharing settings changed".into(),
            ));
        }
        let ids = &request.shared_user_ids;
        if request.visibility != SharingVisibility::Shared {
            if !ids.is_empty() {
                return Err(MediaError::InvalidMedia(
                    "Only Shared accepts recipients".into(),
                ));
            }
            return Ok(());
        }
        if !self.can_share {
            return Err(missing());
        }
        let users = sqlx::query_scalar!(
            "SELECT id FROM users WHERE is_active AND id<>$1 AND id=ANY($2) ORDER BY id FOR SHARE",
            self.account, ids
        ).fetch_all(connection).await?;
        if ids.is_empty() || users.len() != ids.len() {
            return Err(MediaError::InvalidMedia(
                "Choose one or more distinct, active users other than yourself"
                    .into(),
            ));
        }
        Ok(())
    }

    pub async fn collection(&self, id: Uuid) -> Result<SharingSettings> {
        let row = sqlx::query!(
            r#"SELECT c.visibility,c.revision,c.owner_user_id=$2 AS "owned!",
                CASE WHEN c.owner_user_id=$2 AND $3 AND c.visibility='shared'
                  THEN ARRAY(SELECT r.user_id FROM collection_recipients r JOIN users u ON u.id=r.user_id
                             WHERE r.collection_id=c.id AND u.is_active ORDER BY r.user_id)
                  ELSE ARRAY[]::uuid[] END AS "recipients!"
               FROM collection_definitions c WHERE c.id=$1 AND c.owner_type='user'
                 AND c.kind<>'system' AND c.deleted_at IS NULL
                 AND (c.archived_at IS NULL OR c.owner_user_id=$2)
                 AND collection_visible_to(c,$2)
                 AND (c.library_id IS NULL OR content_account_can_read_library($2,c.library_id))"#,
            id,self.account,self.can_share,
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?;
        self.settings(&row.visibility, row.revision, row.owned, row.recipients)
    }

    pub async fn set_collection(
        &self,
        id: Uuid,
        request: SetVisibilityRequest,
    ) -> Result<SharingSettings> {
        if request.channel_progress.is_some() {
            return Err(MediaError::InvalidMedia(
                "Only channels have a saved place".into(),
            ));
        }
        if request.record_listens.is_some() || request.music_assistant.is_some()
        {
            return Err(MediaError::InvalidMedia(
                "Only playlists accept listening preferences".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        let revision = sqlx::query_scalar!(
            "SELECT revision FROM collection_definitions c WHERE id=$1 AND owner_type='user' AND owner_user_id=$2
                AND kind<>'system' AND visibility<>'system' AND deleted_at IS NULL
                AND (library_id IS NULL OR content_account_can_read_library($2,library_id)) FOR UPDATE",
            id, self.account,
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        self.validate(&mut tx, revision, &request).await?;
        let visibility = request.visibility.as_str();
        let updated = sqlx::query_scalar!(
            "UPDATE collection_definitions SET visibility=$2,revision=revision+1,
                etag=concat('collection:',id::text,':v',revision+1),updated_at=now()
             WHERE id=$1 RETURNING revision",
            id,visibility
        ).fetch_one(&mut *tx).await?;
        if request.visibility == SharingVisibility::Shared {
            sqlx::query!(
                "DELETE FROM collection_recipients WHERE collection_id=$1",
                id
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!("INSERT INTO collection_recipients(collection_id,user_id) SELECT $1,unnest($2::uuid[])",
                id,&request.shared_user_ids)
                .execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.settings(visibility, updated, true, request.shared_user_ids)
    }
}

impl SharingRepository {
    pub async fn channel(&self, id: Uuid) -> Result<SharingSettings> {
        let row = sqlx::query!(
            r#"SELECT c.visibility AS "visibility!",c.sharing_revision AS "revision!",
                 channel_shares_progress(c.id) AS "shared_progress!",
                 c.published_by IS NULL AS "owned!",
                 CASE WHEN c.published_by IS NULL AND $3 AND c.visibility='shared'
                    THEN ARRAY(SELECT r.user_id FROM channel_recipients r JOIN users u ON u.id=r.user_id
                               WHERE r.channel_id=c.id AND u.is_active ORDER BY r.user_id)
                    ELSE ARRAY[]::uuid[] END AS "recipients!"
               FROM readable_channels c WHERE c.id=$1 AND c.owner_id=$2"#,
            id,self.account,self.can_share
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?;
        let mut settings = self.settings(
            &row.visibility,
            row.revision,
            row.owned,
            row.recipients,
        )?;
        settings.channel_progress = Some(ChannelProgress::from_shared(
            settings.visibility == SharingVisibility::Private
                || row.shared_progress,
        ));
        Ok(settings)
    }

    pub async fn set_channel(
        &self,
        id: Uuid,
        request: SetVisibilityRequest,
    ) -> Result<SharingSettings> {
        use super::channels::publication;
        if request.record_listens.is_some() || request.music_assistant.is_some()
        {
            return Err(MediaError::InvalidMedia(
                "Only playlists accept listening preferences".into(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query!(
            "SELECT sharing_revision,visibility,shared_progress,document,viewer_template FROM channels WHERE id=$1 AND owner_id=$2 AND published_by IS NULL FOR UPDATE",
            id,self.account
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        self.validate(&mut tx, row.sharing_revision, &request)
            .await?;
        let visibility = request.visibility.as_str();
        let shared = request.visibility != SharingVisibility::Private
            && request.channel_progress.map_or(
                row.visibility == "private" || row.shared_progress,
                |p| p == ChannelProgress::Shared,
            );
        let template = match (request.visibility, row.viewer_template) {
            (SharingVisibility::Private, _) => None,
            (_, Some(template)) => Some(template),
            (_, None) => Some(publication::viewer_template(&row.document)?),
        };
        let updated = sqlx::query_scalar!(
            "UPDATE channels SET visibility=$3,sharing_revision=sharing_revision+1,viewer_template=$4,shared_progress=$5
             WHERE id=$1 AND owner_id=$2 AND published_by IS NULL RETURNING sharing_revision",
            id,self.account,visibility,template.as_ref(),shared
        ).fetch_one(&mut *tx).await?;
        sqlx::query!("DELETE FROM channel_recipients WHERE channel_id=$1 AND owner_id=$2",id,self.account)
            .execute(&mut *tx).await?;
        if request.visibility == SharingVisibility::Shared {
            sqlx::query!("INSERT INTO channel_recipients(channel_id,owner_id,user_id) SELECT $1,$2,unnest($3::uuid[])",
                id,self.account,&request.shared_user_ids)
                .execute(&mut *tx).await?;
        }
        publication::sync_viewers(&mut tx, self.account, id, template.as_ref())
            .await?;
        tx.commit().await?;
        let mut settings =
            self.settings(visibility, updated, true, request.shared_user_ids)?;
        settings.channel_progress = Some(ChannelProgress::from_shared(
            shared || request.visibility == SharingVisibility::Private,
        ));
        Ok(settings)
    }
}
