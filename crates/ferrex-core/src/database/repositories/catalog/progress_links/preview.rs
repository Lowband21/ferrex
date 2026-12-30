//! The preview returns counts and labels. Raw rows and viewer identities are
//! only used while holding the same transaction as the watch ledger.
use super::*;

#[derive(Default)]
struct State {
    watched: bool,
    plays: u64,
    bookmarks: i64,
}

pub(super) struct Snapshot {
    pub version: String,
    pub outcome: String,
    pub incomplete: BTreeSet<Uuid>,
    people: BTreeMap<(Uuid, Uuid), [State; 2]>,
}

pub(super) async fn snapshot(
    db: &mut PgConnection,
    links: &[Link],
) -> Result<Snapshot> {
    let data = serde_json::to_value(links)?;
    let mut people = BTreeMap::<(Uuid, Uuid), [State; 2]>::new();
    let mut digest = Sha256::new();
    let mut outcome = Sha256::new();
    let mut incomplete = BTreeSet::new();
    let keys = links
        .iter()
        .map(|l| l.target_key.clone())
        .collect::<Vec<_>>();
    for member in sqlx::query!("SELECT source_key,target_key,reviewed_at FROM ferrex.reviewed_watch_links
           WHERE target_key=ANY($1) ORDER BY source_key",&keys).fetch_all(&mut *db).await?{
        digest.update(serde_json::to_vec(&(member.source_key,member.target_key,member.reviewed_at))?);
    }
    let rows = sqlx::query_file!(
        "src/database/repositories/catalog/progress_links/observations.sql",
        data
    )
    .fetch_all(&mut *db)
    .await?;
    for row in rows {
        if !row.ready {
            incomplete.insert(row.item);
        }
        digest.update([u8::from(row.ready)]);
        digest.update(row.item.as_bytes());
        digest.update(row.owner.as_bytes());
        digest.update([u8::from(row.here)]);
        digest.update(row.version);
        digest.update(row.plays.to_be_bytes());
        outcome.update(row.item.as_bytes());
        outcome.update(row.owner.as_bytes());
        outcome.update([u8::from(row.here), u8::from(row.watched)]);
        outcome.update(row.plays.to_be_bytes());
        outcome.update(row.bookmarks.to_be_bytes());
        let pair = people.entry((row.item, row.owner)).or_default();
        pair[usize::from(!row.here)] = State {
            watched: row.watched,
            plays: u64::try_from(row.plays).map_err(|_| invalid())?,
            bookmarks: row.bookmarks,
        };
    }
    Ok(Snapshot {
        people,
        incomplete,
        version: format!("{:x}", digest.finalize()),
        outcome: format!("{:x}", outcome.finalize()),
    })
}

pub(super) fn fill(
    preview: &mut ProgressPreview,
    before: &Snapshot,
    after: &Snapshot,
) -> Result<()> {
    let mut accounts = BTreeSet::new();
    for ((item, owner), prior) in &before.people {
        let Some(row) = preview.rows.iter_mut().find(|r| r.item == *item)
        else {
            continue;
        };
        accounts.insert(*owner);
        row.viewers += 1;
        row.completed_here += u64::from(prior[0].watched);
        row.completed_there += u64::from(prior[1].watched);
        row.bookmarks += (prior[0].bookmarks + prior[1].bookmarks) as u64;
        row.both_bookmarked +=
            u64::from(prior[0].bookmarks > 0 && prior[1].bookmarks > 0);
        let empty = [State::default(), State::default()];
        let next = after.people.get(&(*item, *owner)).unwrap_or(&empty);
        // Watch setup on an older server may have been interrupted.
        // Reject a merge if replaying the remaining evidence would lose
        // any account's existing completion floor or move a bookmark.
        if (0..2).any(|i| {
            prior[i].bookmarks != next[i].bookmarks
                || (preview.change == ProgressChange::Merge
                    && next[i].plays < prior[i].plays)
        }) {
            return Err(MediaError::Conflict(
                "watch_state_initialization_required".into(),
            ));
        }
        for i in 0..2 {
            row.counts_before[i] =
                row.counts_before[i].saturating_add(prior[i].plays);
            row.counts_after[i] =
                row.counts_after[i].saturating_add(next[i].plays);
        }
        row.gained +=
            u64::from((0..2).any(|i| !prior[i].watched && next[i].watched));
        row.lost +=
            u64::from((0..2).any(|i| prior[i].watched && !next[i].watched));
    }
    preview.viewers = accounts.len() as u64;
    Ok(())
}
