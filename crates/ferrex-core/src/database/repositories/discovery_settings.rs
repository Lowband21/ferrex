//! Singleton server routing override with optimistic concurrency.
use crate::{
    api::types::discovery_settings::DiscoveryModelOverride,
    error::{MediaError, Result},
};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryModelSettingsRecord {
    pub revision: i64,
    pub model_override: Option<DiscoveryModelOverride>,
    pub updated_at: Option<DateTime<Utc>>,
}
struct StoredRow {
    revision: i64,
    model: Option<String>,
    provider: Option<String>,
    updated_at: Option<DateTime<Utc>>,
}
#[derive(Debug, Clone)]
pub struct DiscoveryModelSettingsRepository {
    pool: PgPool,
}
impl DiscoveryModelSettingsRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
    fn record(row: StoredRow) -> Result<DiscoveryModelSettingsRecord> {
        let model = row.model;
        let provider = row.provider;
        let model_override = match (model, provider) {
            (None, None) => None,
            (Some(model), Some(provider)) => {
                Some(DiscoveryModelOverride { model, provider })
            }
            _ => {
                return Err(MediaError::Internal(
                    "Invalid Discovery settings record".into(),
                ));
            }
        };
        if let Some(value) = &model_override {
            value.validate().map_err(|_| {
                MediaError::Internal("Invalid Discovery settings record".into())
            })?;
        }
        Ok(DiscoveryModelSettingsRecord {
            revision: row.revision,
            model_override,
            updated_at: row.updated_at,
        })
    }
    pub async fn get(&self) -> Result<DiscoveryModelSettingsRecord> {
        let row=sqlx::query_as!(StoredRow,"SELECT revision,model,provider,updated_at FROM ferrex.discovery_model_settings WHERE singleton=true")
            .fetch_one(&self.pool).await.map_err(|_| MediaError::Internal("Discovery settings could not be loaded".into()))?;
        Self::record(row)
    }
    pub async fn compare_and_set(
        &self,
        expected: i64,
        value: Option<&DiscoveryModelOverride>,
        admin: Uuid,
    ) -> Result<DiscoveryModelSettingsRecord> {
        if expected < 0 || expected == i64::MAX {
            return Err(MediaError::InvalidMedia(
                "Invalid Discovery settings revision".into(),
            ));
        }
        if let Some(value) = value {
            value
                .validate()
                .map_err(|e| MediaError::InvalidMedia(e.into()))?;
        }
        let row=sqlx::query_as!(StoredRow,"UPDATE ferrex.discovery_model_settings SET revision=revision+1,model=$2,provider=$3,updated_at=now(),updated_by=$4 WHERE singleton=true AND revision=$1 RETURNING revision,model,provider,updated_at",expected,value.map(|v|v.model.as_str()),value.map(|v|v.provider.as_str()),admin)
            .fetch_optional(&self.pool).await.map_err(|_| MediaError::Internal("Discovery settings could not be saved".into()))?
            .ok_or_else(|| MediaError::Conflict("Discovery settings changed. Reload before saving.".into()))?;
        Self::record(row)
    }
}
