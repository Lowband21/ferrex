//! A group has a fixed order until it stops. A new group evaluates the
//! publisher's current rule and resolves the saved occurrence in that order.
use super::*;
mod delivery;
mod order;
mod pages;
mod solo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistChange {
    Start,
    Current(Uuid),
    Previous(Uuid),
    Next(Uuid),
    Finished(Uuid),
    Pick(Uuid, Uuid),
}

#[derive(Debug, Clone)]
pub struct PlaylistProgramme {
    pub occurrence: Uuid,
    pub entry: Uuid,
    pub file: Uuid,
    pub target: ItemRef,
    pub rendition: RenditionId,
    pub title: String,
    pub name: String,
    pub personal_queue: bool,
    pub previous: bool,
    pub next: bool,
    pub shared: bool,
    pub record_listens: bool,
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
}

/// Derived from the hub's current membership, never from an HTTP body.
#[derive(Debug, Clone, Copy)]
pub struct PlaylistSeat {
    /// The authenticated login accepting this occurrence, never a body field.
    pub login: Uuid,
    pub station: Uuid,
    pub occurrence: Uuid,
    pub checkpoint: bool,
    pub order: Option<OrderDelivery>,
}

/// Only a current hub admission can pin a mixed-order delivery.
#[derive(Debug, Clone, Copy)]
pub struct OrderDelivery {
    pub prior_session: Option<Uuid>,
    pub target: ItemRef,
    pub file: Uuid,
    pub rendition: RenditionId,
    pub record_history: bool,
}

#[derive(Debug, Clone, Copy)]
struct PersonalOrder {
    policy: i64,
    corpus: i64,
    key: Uuid,
    repeat: QueueRepeat,
}

struct Published {
    queue: Option<PersonalOrder>,
    library: LibraryId,
    id: Uuid,
    station: Uuid,
    name: String,
    owner: Uuid,
    rule: Option<PlaylistRule>,
    shared: bool,
    listens: bool,
}

impl PostgresCatalogRepository {
    /// Only the hub can create a session. Resolving an audience member or
    /// reconnecting a renderer never reevaluates a smart rule.
    pub async fn playlist_programme(
        &self,
        actor: &AuthorizedCorpus,
        station: Uuid,
        change: PlaylistChange,
        viewers: &[AuthorizedCorpus],
    ) -> Result<Option<PlaylistProgramme>> {
        self.require_family(LibraryFamily::Music)?;
        let shelves = actor
            .library_ids()
            .iter()
            .map(|id| id.0)
            .collect::<Vec<_>>();
        let library=LibraryId(sqlx::query_scalar!(
            "SELECT library_id AS \"library_id!\" FROM ferrex.catalog_playlists WHERE station=$1 AND library_id=ANY($2::uuid[]) AND owner_id IS NOT NULL
            UNION ALL SELECT library_id FROM ferrex.catalog_play_queues WHERE listening_station=$1 AND library_id=ANY($2::uuid[]) AND account_id=$3",
            station,&shelves,actor.account_id()
        ).fetch_optional(&self.pool).await?.ok_or_else(missing)?);
        let mut tx = self.authorized(actor, library).await?;
        sharing::lock_publication(&mut tx, station, library).await?;
        if Self::snapshot_on(&mut tx, library).await?.1 != LibraryFamily::Music
        {
            return Err(missing());
        }
        let published=if let Some(row)=sqlx::query!(
            r#"SELECT q.queue_key,q.repeat_mode,q.playlist_listens
                 FROM ferrex.catalog_play_queues q
                 WHERE q.listening_station=$1 AND q.library_id=$2 AND q.account_id=$3
                   AND EXISTS(SELECT FROM ferrex.listening_sources($3,$2) WHERE station=$1)"#,
            station,library.0,actor.account_id()
        ).fetch_optional(&mut *tx).await?{
            let repeat=match row.repeat_mode.as_str(){
                "one"=>QueueRepeat::One,"all"=>QueueRepeat::All,"off"=>QueueRepeat::Off,
                _=>return Err(invalid()),
            };
            Published{library,id:row.queue_key,station,name:"My queue".into(),owner:actor.account_id(),
                shared:false,listens:row.playlist_listens,rule:None,queue:Some(PersonalOrder{
                    key:row.queue_key,repeat,policy:actor.policy_revision(),corpus:actor.corpus_revision()
                })}
        }else{
        let row=sqlx::query!(
            r#"SELECT p.id AS "id!",p.name AS "name!",p.owner_id AS "owner!",p.rule,
               p.shared_progress AS "shared!",p.record_listens AS "listens!"
               FROM ferrex.readable_playlists($1,$2) p
               WHERE p.station=$3
                 AND p.owner_id IS NOT NULL AND ferrex.content_account_can_read_library(p.owner_id,$2)"#,
            actor.account_id(),library.0,station
        ).fetch_optional(&mut *tx).await?.ok_or_else(missing)?;
        Published{queue:None,library,id:row.id,station,name:row.name,owner:row.owner,
            rule:row.rule.map(serde_json::from_value).transpose()?,shared:row.shared,listens:row.listens}
        };
        for seat in viewers {
            Self::ensure_current(&mut tx, seat, library, self.features).await?;
            if !sqlx::query_scalar!(
                r#"SELECT EXISTS(SELECT FROM ferrex.listening_sources($1,$2) WHERE station=$3) AS "visible!""#,
                seat.account_id(),library.0,station
            ).fetch_one(&mut *tx).await?{return Err(missing());}
        }
        let resolved = published
            .resolve(&mut tx, actor.account_id(), change)
            .await?;
        tx.commit().await?;
        Ok(resolved)
    }
}
