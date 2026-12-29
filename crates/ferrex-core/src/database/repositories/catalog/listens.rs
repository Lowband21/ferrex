//! A scrobble is attached to one counted session. A retry, a device move
//! and a later position update cannot publish a second listen. No paths,
//! credentials or network work belong in these transactions.
use super::*;
use uuid::Uuid;

pub enum Link {
    Inspect,
    Connect,
    Remove,
}

pub struct Listen {
    pub id: Uuid,
    pub at: i64,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub recording: Option<Uuid>,
    pub release: Option<Uuid>,
}

#[derive(Clone, Copy)]
pub enum Delivery {
    Sent,
    Rejected,
    Missing,
    Unknown,
    Limited,
}

impl PostgresCatalogRepository {
    pub async fn listening_link(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        destination: Option<&[u8]>,
        change: Link,
    ) -> Result<ListenStatus> {
        let mut tx = self.authorized(corpus, library).await?;
        if Self::snapshot_on(&mut tx, library).await?.1 != LibraryFamily::Music
        {
            return Err(missing());
        }
        let account = corpus.account_id();
        let id = library.0;
        match change {
            Link::Inspect => {}
            Link::Connect => {
                let profile = destination
                    .filter(|d| d.len() == 32)
                    .ok_or_else(invalid)?;
                // An operator rotation needs a new opt-in. Never reassign a
                // listening queue to another account or another token.
                sqlx::query!(
                    "DELETE FROM ferrex.catalog_listening_links
                     WHERE account_id=$1 AND library_id=$2 AND destination<>$3",
                    account,
                    id,
                    profile
                )
                .execute(&mut *tx)
                .await?;
                sqlx::query!(
                    "INSERT INTO ferrex.catalog_listening_links(account_id, library_id, destination)
                     VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
                    account,id,profile
                ).execute(&mut *tx).await?;
            }
            Link::Remove => {
                sqlx::query!(
                    "DELETE FROM ferrex.catalog_listening_links WHERE account_id=$1 AND library_id=$2",
                    account,id
                ).execute(&mut *tx).await?;
            }
        }
        let row = sqlx::query!(
            r#"SELECT l.destination,
                      count(*) FILTER (WHERE d.state='sent') AS "sent!",
                      count(*) FILTER (WHERE d.state='ready' OR
                        d.state='sending' AND d.changed_at > now() - interval '1 minute') AS "waiting!",
                      count(*) FILTER (WHERE d.state='unknown' OR
                        d.state='sending' AND d.changed_at <= now() - interval '1 minute') AS "uncertain!",
                      count(*) FILTER (WHERE d.state='rejected') AS "rejected!",
                      count(*) FILTER (WHERE d.state='missing') AS "incomplete!"
               FROM ferrex.catalog_listening_links l LEFT JOIN ferrex.catalog_listen_deliveries d
                 ON d.account_id=l.account_id AND d.library_id=l.library_id
               WHERE l.account_id=$1 AND l.library_id=$2 GROUP BY l.destination"#,
            account,id
        ).fetch_optional(&mut *tx).await?;
        tx.commit().await?;
        Ok(row.map_or_else(ListenStatus::default, |row| ListenStatus {
            user: None,
            linked: true,
            enabled: destination == Some(row.destination.as_slice()),
            sent: row.sent as u64,
            waiting: row.waiting as u64,
            uncertain: row.uncertain as u64,
            rejected: row.rejected as u64,
            incomplete: row.incomplete as u64,
        }))
    }

    /// Stage only the just-confirmed observation. An importer never invokes
    /// this, nor can it create a catalog_history row.
    pub async fn queue_listen(
        &self,
        corpus: &AuthorizedCorpus,
        target: ItemRef,
        profile: &[u8],
        session: Uuid,
        offline: bool,
    ) -> Result<bool> {
        let mut tx = self.authorized(corpus, target.library).await?;
        let account = corpus.account_id();
        let row = sqlx::query!(
            "INSERT INTO ferrex.catalog_listen_deliveries(account_id,library_id,session_id,state)
             SELECT h.account_id,h.library_id,h.session_id,'ready'
               FROM ferrex.catalog_listening_links l JOIN ferrex.catalog_history h
                 ON h.account_id=l.account_id AND h.library_id=l.library_id
               JOIN ferrex.catalog_music_audio a ON a.library_id=h.library_id AND a.id=h.item_id
              WHERE h.account_id=$1 AND h.library_id=$2 AND h.item_id=$3 AND l.destination=$4
                AND h.session_id=CASE WHEN $6 THEN $5 ELSE COALESCE((SELECT s.continued_session
                    FROM ferrex.catalog_leases s WHERE s.id=$5 AND s.account_id=$1 AND s.library_id=$2
                    AND s.item_id=$3),$5) END
                AND (h.offline_event IS NOT NULL)=$6 AND h.counted_at IS NOT NULL
                AND h.first_play>=l.enabled_at AND h.first_play<=clock_timestamp()
             ON CONFLICT DO NOTHING",
            account,target.library.0,target.item.0,profile,session,offline
        ).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(row.rows_affected() == 1)
    }

    pub async fn next_listen(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        profile: &[u8],
    ) -> Result<Option<Listen>> {
        let mut tx = self.authorized(corpus, library).await?;
        let row = sqlx::query!(
            r#"WITH pick AS (
                   SELECT d.session_id
                   FROM ferrex.catalog_listen_deliveries d JOIN ferrex.catalog_listening_links l
                     ON d.library_id=l.library_id AND d.account_id=l.account_id
                   WHERE d.account_id=$1 AND d.library_id=$2 AND l.destination=$3 AND d.state='ready'
                     AND (d.next_try IS NULL OR d.next_try <= clock_timestamp())
                     AND NOT EXISTS (SELECT 1 FROM ferrex.catalog_listen_deliveries p
                         WHERE p.account_id=d.account_id AND p.state='ready' AND p.next_try>clock_timestamp())
                   ORDER BY d.changed_at, d.session_id LIMIT 1 FOR UPDATE OF d SKIP LOCKED
                 ), claim AS (
                   UPDATE ferrex.catalog_listen_deliveries d SET state='sending',changed_at=clock_timestamp()
                   FROM pick p WHERE d.account_id=$1 AND d.library_id=$2 AND d.session_id=p.session_id
                   RETURNING d.session_id
                 )
                 SELECT h.session_id AS "session_id!",floor(extract(epoch FROM h.first_play))::bigint AS "at!",
                    i.title AS "title!", n.notes #>> '{music,artists,0}' AS artist,
                    n.notes #>> '{music,album}' AS album,
                    n.notes #>> '{music,recording_id}' AS recording, n.notes #>> '{music,release_id}' AS release
                 FROM claim c JOIN ferrex.catalog_history h ON h.account_id=$1 AND h.session_id=c.session_id
                 JOIN ferrex.catalog_items i ON i.id=h.item_id AND i.library_id=h.library_id
                 LEFT JOIN ferrex.catalog_media_notes n ON n.item_id=h.item_id AND n.library_id=h.library_id"#,
            corpus.account_id(), library.0, profile
        ).fetch_optional(&mut *tx).await?;
        tx.commit().await?;
        Ok(row.map(|r| Listen {
            id: r.session_id,
            at: r.at,
            title: r.title,
            artist: r.artist,
            album: r.album,
            recording: r.recording.and_then(|s| s.parse().ok()),
            release: r.release.and_then(|s| s.parse().ok()),
        }))
    }

    pub async fn listen_result(
        &self,
        corpus: &AuthorizedCorpus,
        library: LibraryId,
        profile: &[u8],
        session: Uuid,
        result: Delivery,
    ) -> Result<()> {
        let status = match result {
            Delivery::Sent => "sent",
            Delivery::Rejected => "rejected",
            Delivery::Missing => "missing",
            Delivery::Unknown => "unknown",
            Delivery::Limited => "ready",
        };
        sqlx::query!(
            "UPDATE ferrex.catalog_listen_deliveries d SET
                 state=$5,changed_at=clock_timestamp(),
                 next_try=CASE WHEN $5='ready' THEN clock_timestamp()+interval '5 minutes' ELSE NULL END
             FROM ferrex.catalog_listening_links l
             WHERE d.account_id=$1 AND d.library_id=$2 AND l.account_id=d.account_id AND l.library_id=d.library_id
               AND d.session_id=$3 AND l.destination=$4 AND d.state='sending'",
            corpus.account_id(),library.0,session,profile,status
        ).execute(&self.pool).await?;
        Ok(())
    }
}
