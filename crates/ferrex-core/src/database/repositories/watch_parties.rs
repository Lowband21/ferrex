//! Watch parties as the hub wrote them down, so that a restart of the server
//! does not end them. Only the hub knows what is in one.

use super::channels::{PostgresChannelRepository, ProgrammeReport};
use serde::{Serialize, de::DeserializeOwned};
use sqlx::PgPool;
use tracing::warn;
use uuid::Uuid;

use crate::error::Result;

#[derive(Clone, Debug)]
pub struct WatchParties {
    pool: PgPool,
}

impl WatchParties {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Every party of the server before this one. One that this version
    /// cannot read is over. The newest is first, because a server that could
    /// not read its parties leaves them here beside those that came after.
    pub async fn load<Party: DeserializeOwned>(&self) -> Result<Vec<Party>> {
        let rows = sqlx::query!(
            "SELECT room, saved FROM watch_parties ORDER BY saved_at DESC"
        )
        .fetch_all(&self.pool)
        .await?;
        let mut parties = Vec::with_capacity(rows.len());
        let mut unknown = Vec::new();
        for row in rows {
            match serde_json::from_value(row.saved) {
                Ok(party) => parties.push(party),
                Err(error) => {
                    warn!(%error, "a watch party of another version is over");
                    unknown.push(row.room);
                }
            }
        }
        if !unknown.is_empty() {
            sqlx::query!(
                "DELETE FROM watch_parties WHERE room = ANY($1)",
                &unknown
            )
            .execute(&self.pool)
            .await?;
        }
        Ok(parties)
    }

    /// Writes what changed at once. A party without a value is over.
    pub async fn save<Party: Serialize>(
        &self,
        changes: &[(Uuid, Option<Party>)],
    ) -> Result<()> {
        let mut all = self.pool.begin().await?;
        Self::write(&mut all, changes).await?;
        all.commit().await?;
        Ok(())
    }

    /// The party snapshot and its installed schedule move together across
    /// a restart. A released renderer cannot put itself back in the store.
    pub async fn save_programme<Party: Serialize>(
        &self,
        report: ProgrammeReport,
        party: Option<&Party>,
    ) -> Result<()> {
        let channels = PostgresChannelRepository::new(self.pool.clone());
        let mut tx = self.pool.begin().await?;
        let accepted = channels.report_programme_on(&mut tx, report).await?;
        let keep = party.filter(|_| accepted && !report.release);
        Self::write(&mut tx, &[(report.room, keep)]).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn write<Party: Serialize>(
        all: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        changes: &[(Uuid, Option<Party>)],
    ) -> Result<()> {
        let mut over = Vec::new();
        let mut rooms = Vec::new();
        let mut saved = Vec::new();
        for (room, party) in changes {
            match party {
                Some(party) => {
                    rooms.push(*room);
                    saved.push(serde_json::to_value(party)?);
                }
                None => over.push(*room),
            }
        }
        if !over.is_empty() {
            sqlx::query!(
                "DELETE FROM watch_parties WHERE room = ANY($1)",
                &over
            )
            .execute(&mut **all)
            .await?;
        }
        if !rooms.is_empty() {
            sqlx::query!(
                "INSERT INTO watch_parties (room, saved)
                 SELECT * FROM unnest($1::uuid[], $2::jsonb[])
                 ON CONFLICT (room) DO UPDATE
                 SET saved = EXCLUDED.saved, saved_at = now()",
                &rooms,
                &saved
            )
            .execute(&mut **all)
            .await?;
        }
        Ok(())
    }
}
