//! A direct episode open keeps the exact requested cut. Only a unique
//! placement can continue automatically in the reader's series order.
use super::super::super::playback_ui::orders::Selection;
use super::*;
use ferrex_client_core::play_order;
use ferrex_core::api::types::catalog::{
    EntryStart, ItemRef, PlayBlock, PlayBlockKind, PlayTarget,
};

pub(in super::super) struct Direct {
    connection: CatalogConnection,
    first: CatalogCall,
    parent: ItemRef,
    scheme: String,
    position: u32,
    revision: i64,
    subject: CatalogTarget,
    start: EntryStart,
    version: Option<Uuid>,
}

impl Direct {
    pub(in super::super) fn from_detail(
        s: &Surface,
        subject: &CatalogTarget,
    ) -> Option<Self> {
        let detail = s.detail.as_ref()?;
        if !s.browser.enabled
            || detail.summary.target != *subject
            || detail.summary.kind != "tv.episode"
        {
            return None;
        }
        let at = detail.overview.as_ref()?.episode_order.as_ref()?;
        let first = s.session()?.episode_continuation(detail).ok()?;
        let parent = ItemRef {
            library: order_bridge::reference(subject)?.library,
            item: at.parent,
        };
        let version =
            Some(detail.preferred_playback()?.rendition.parse().ok()?);
        let start = detail
            .media
            .as_ref()
            .and_then(|m| m.viewer.as_ref())
            .filter(|v| !v.finished)
            .and_then(|v| v.position_ms)
            .filter(|&v| v > 0)
            .map_or(EntryStart::Beginning, EntryStart::Resume);
        Some(Self {
            connection: s.connection.clone(),
            first,
            parent,
            subject: subject.clone(),
            scheme: at.scheme.clone(),
            position: at.position,
            revision: at.revision,
            version,
            start,
        })
    }

    async fn read(self) -> Option<Arc<FirstPage>> {
        let reply = self.connection.exchange(&self.first).await.ok()?;
        let CatalogData::Children(order) = reply.data else {
            return None;
        };
        let head = order.entries.first()?;
        if order_bridge::reference(&order.parent) != Some(self.parent)
            || order.scheme != self.scheme
            || order.revision != self.revision
            || head.position != self.position
            || head.child != self.subject
        {
            return None;
        }
        let titles = order.page?.titles;
        let title = titles.first()?;
        if !title.available
            || title.target != self.subject
            || title.kind != "tv.episode"
        {
            return None;
        }
        let kind = if order.scheme == "story" {
            PlayBlockKind::Story
        } else {
            PlayBlockKind::Season
        };
        finite::finish(
            self.connection,
            Some((self.parent, kind)),
            finite::Window {
                titles,
                seasons: order
                    .cards
                    .into_iter()
                    .map(|card| card.season)
                    .collect(),
                cursor: reply.next,
            },
            0,
            OpenPlayback::Play,
        )
        .await
    }

    pub(in super::super) async fn selection(self) -> Option<Selection> {
        let (start, version) = (self.start, self.version);
        let page = self.read().await?;
        let (parent, kind) = page.parent?;
        let block = PlayBlock {
            id: Uuid::new_v4(),
            parent,
            kind,
            following: page.following,
            stop: page.stop,
        };
        let total = page.order.window(0, 0).total as usize;
        let mut titles = Vec::with_capacity(total);
        let mut entries = Vec::with_capacity(total);
        while entries.len() < total {
            let window = page.order.window(entries.len() as u32, 100);
            if window.rows.is_empty() {
                return None;
            }
            for row in window.rows {
                let target = PlayTarget::catalog(order_bridge::reference(
                    &row.title.target,
                )?);
                let mut entry =
                    play_order::entry(target, EntryStart::Beginning);
                if entries.is_empty() {
                    entry.start = start;
                    entry.target.version = version;
                }
                entry.block = Some(block.id);
                entries.push(entry);
                titles.push(row.title.title);
            }
        }
        Some(Selection {
            entries,
            titles,
            blocks: vec![block],
            source: None,
        })
    }
}

pub(in super::super) fn prepare(
    s: &mut Surface,
    replay: bool,
) -> Option<Task<DomainMessage>> {
    if s.lists.visible
        || s.sequence.lineup.current().is_some()
        || s.sequence.parent.is_some()
    {
        return None;
    }
    let read = Direct::from_detail(s, &s.detail.as_ref()?.summary.target)?;
    s.busy = true;
    s.nav.refresh();
    let token = s.token();
    Some(Task::perform(read.read(), move |result| {
        msg(Message::EpisodeOrder(token, replay, result))
    }))
}

/// Keep the current detail, selected version and resume prompt. Even if
/// the ordering was edited concurrently, the user can still play this cut
/// through the normal authorization and startup path.
pub(in super::super) fn attach(
    s: &mut Surface,
    result: Option<Arc<FirstPage>>,
) -> bool {
    let Some(detail) = s.detail.as_ref() else {
        return false;
    };
    if detail.summary.kind != "tv.episode"
        || s.sequence.lineup.current().is_some()
    {
        return false;
    }
    if let Some(page) = result.filter(|p| {
        p.order
            .current()
            .is_some_and(|r| r.title.target == detail.summary.target)
    }) {
        let page = Arc::unwrap_or_clone(page);
        s.sequence.lineup = page.order;
        s.sequence.parent = page.parent;
        s.sequence.next_season = page.following;
        s.sequence.stop = page.stop;
        return true;
    }
    let mut order = CatalogLineup::default();
    if !order.insert(vec![detail.summary.clone()], false)
        || order.choose(1).is_none()
    {
        return false;
    }
    s.sequence.lineup = order;
    s.sequence.parent = None;
    s.sequence.next_season = None;
    s.sequence.stop = None;
    true
}
