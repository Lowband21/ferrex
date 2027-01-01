//! Ask for the viewer's current season before starting a mixed order.
//! Page reads cannot grant playback, alter history or stop the active session.
use super::*;
use ferrex_core::api::types::catalog::{EpisodeSpanPage, ItemId};
use ferrex_model::{Media, SeasonID};

#[derive(Default)]
struct Pages {
    seen: HashSet<Uuid>,
    files: HashSet<Uuid>,
    entries: Vec<PlayEntry>,
    titles: Vec<String>,
    block: Option<PlayBlock>,
    observation: Option<([u8; 32], u16)>,
}

impl Pages {
    fn accept(&mut self, page: EpisodeSpanPage) -> Option<bool> {
        if !page.valid() || usize::from(page.offset) != self.entries.len() {
            return None;
        }
        let mark = (page.observation, page.total);
        if *self.observation.get_or_insert(mark) != mark {
            return None;
        }
        let reference = |id| ItemRef {
            library: page.library,
            item: ItemId(id),
        };
        let parent = reference(page.season);
        let following = page.following.map(reference);
        let block = self.block.get_or_insert_with(|| PlayBlock {
            id: Uuid::new_v4(),
            kind: PlayBlockKind::Season,
            parent,
            following,
            stop: page.stop,
        });
        if block.parent != parent
            || block.following != following
            || block.stop != page.stop
        {
            return None;
        }
        for episode in page.episodes {
            if !self.seen.insert(episode.id) || !self.files.insert(episode.file)
            {
                return None;
            }
            let target = PlayTarget {
                reference: reference(episode.id),
                kind: QueueMedia::Episode,
                version: Some(episode.file),
            };
            let mut one = play_order::entry(target, EntryStart::Beginning);
            one.block = Some(block.id);
            self.entries.push(one);
            self.titles.push(episode.title);
        }
        Some(self.entries.len() == usize::from(page.total))
    }
}

pub(super) async fn resolve(
    client: &CatalogConnection,
    grant: &FeatureGrant,
    library: LibraryId,
    origin: MediaID,
) -> Option<Selection> {
    let mut run = Pages::default();
    loop {
        let offset = u16::try_from(run.entries.len()).ok()?;
        let call = OrderAction::Episodes {
            library,
            origin,
            offset,
        };
        let OrderReply::Episodes(page) =
            client.working_order(grant, call).await.ok()?
        else {
            return None;
        };
        if run.accept(page)? {
            break;
        }
    }
    Some(Selection {
        entries: run.entries,
        titles: run.titles,
        blocks: vec![run.block?],
        source: None,
    })
}

pub(super) fn owner(state: &State, id: MediaID) -> Option<LibraryId> {
    match state.domains.ui.state.repo_accessor.get(&id).ok()? {
        Media::Series(r) => Some(r.library_id),
        Media::Season(r) => Some(r.library_id),
        Media::Episode(r) => Some(r.library_id),
        _ => None,
    }
}

pub(super) fn add(
    state: &mut State,
    library: LibraryId,
    id: MediaID,
    place: Place,
) -> Option<Task<DomainMessage>> {
    let (client, grant) = connection(state)?;
    let key = Uuid::new_v4();
    state.orders.load = Some(key);
    state.orders.notice = None;
    state.orders.panel = Panel::Current;
    Some(Task::perform(
        async move { resolve(&client, &grant, library, id).await },
        move |items| selected(key, place, items),
    ))
}

pub(super) fn next(
    state: &mut State,
    item: ItemRef,
) -> Option<Task<DomainMessage>> {
    let id = MediaID::Season(SeasonID(item.item.0));
    add(state, item.library, id, Place::Append)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::types::catalog::{ORDER_WINDOW, SpanEpisode};

    fn page(offset: u16) -> EpisodeSpanPage {
        let total = ORDER_WINDOW as u16 + 1;
        EpisodeSpanPage {
            library: LibraryId(Uuid::from_u128(81)),
            origin: MediaID::Season(SeasonID(Uuid::from_u128(82))),
            season: Uuid::from_u128(82),
            following: Some(Uuid::from_u128(83)),
            stop: None,
            total,
            offset,
            observation: [11; 32],
            episodes: (offset..total)
                .take(ORDER_WINDOW)
                .map(|n| SpanEpisode {
                    id: Uuid::from_u128(100 + n as u128),
                    file: Uuid::from_u128(200 + n as u128),
                    title: n.to_string(),
                })
                .collect(),
        }
    }
    #[test]
    fn another_season_is_only_an_offer_and_the_first_page_cannot_be_spliced() {
        let first = page(0);
        let second = page(ORDER_WINDOW as u16);
        for i in 0..4 {
            let mut run = Pages::default();
            assert_eq!(run.accept(first.clone()), Some(false));
            let mut next = second.clone();
            match i {
                0 => next.observation[0] = 88,
                1 => next.following = None,
                2 => next.episodes[0].file = first.episodes[0].file,
                _ => next.episodes[0].id = first.episodes[0].id,
            }
            assert!(run.accept(next).is_none());
        }
        let mut valid = Pages::default();
        assert_eq!(valid.accept(first.clone()), Some(false));
        assert_eq!(valid.accept(second), Some(true));
        let block = valid.block.unwrap();
        assert_eq!(block.following.unwrap().item.0, first.following.unwrap());
        assert_eq!(valid.entries.len(), ORDER_WINDOW + 1);
        assert_eq!(
            valid.entries[0].target.version,
            Some(first.episodes[0].file)
        );
        assert!(valid.entries.iter().all(|e| e.block == Some(block.id)));
    }
}
