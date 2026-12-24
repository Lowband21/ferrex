//! Sharing controls only access to a definition. The caller's library policy,
//! personal watch state and the author's right to edit stay independent.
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

impl SharingRepository {
    pub fn new(pool: &PgPool, permissions: &UserPermissions) -> Self {
        Self {
            pool: pool.clone(),
            account: permissions.user_id,
            can_share: permissions.has_permission(USERS_SHARE_WITH),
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

    fn settings(
        &self,
        visibility: &str,
        revision: i64,
        is_owner: bool,
        recipients: Vec<Uuid>,
    ) -> Result<SharingSettings> {
        let visibility = match visibility {
            "private" => SharingVisibility::Private,
            "public" => SharingVisibility::Public,
            "shared" => SharingVisibility::Shared,
            _ => return Err(missing()),
        };
        let can_share_with_users = is_owner && self.can_share;
        Ok(SharingSettings {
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
    async fn validate(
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
