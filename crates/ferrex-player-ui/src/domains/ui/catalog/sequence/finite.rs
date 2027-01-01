//! Freeze a release or the current season before a desktop queue can be
//! edited. A Play next must never drop the remainder of another disc, or
//! make a subsequent season part of an existing queue.
use super::*;
use ferrex_core::api::types::catalog::{
    ItemRef, MAX_QUEUE_ITEMS, PlayBlockKind,
};

type Parent = (ItemRef, PlayBlockKind);

pub(super) fn parent(s: &Surface) -> Option<Parent> {
    if !s.browser.enabled || s.detail.as_ref()?.summary.kind == "music.artist" {
        return None;
    }
    order_bridge::source_block(s)
}

/// A story film or special without an episode number doesn't create its
/// own season. Keep track across page boundaries and finish exactly once.
#[derive(Default)]
struct Season {
    number: Option<u32>,
}

impl Season {
    /// Keep a numbering break distinct from the next season. A direct
    /// selection is allowed to start after a gap, never to auto-skip one.
    pub(super) fn stop(
        has_prior: bool,
        available: bool,
        gap: bool,
    ) -> Option<EpisodeBoundary> {
        if !has_prior {
            None
        } else if !available {
            Some(EpisodeBoundary::Unavailable)
        } else if gap {
            Some(EpisodeBoundary::NumberingGap)
        } else {
            None
        }
    }

    fn boundary(&mut self, next: Option<u32>) -> bool {
        let Some(next) = next else {
            return false;
        };
        *self.number.get_or_insert(next) != next
    }
}

pub(super) struct Window {
    pub(super) titles: Vec<CatalogTitle>,
    pub(super) seasons: Vec<Option<u32>>,
    pub(super) cursor: Option<CatalogCall>,
}

pub(super) async fn finish(
    connection: CatalogConnection,
    parent: Option<Parent>,
    mut page: Window,
    place: usize,
    launch: OpenPlayback,
) -> Option<Arc<FirstPage>> {
    let episode = matches!(
        parent,
        Some((_, PlayBlockKind::Story | PlayBlockKind::Season))
    );
    let mut season = Season::default();
    let mut titles = Vec::new();
    let mut following = None;
    let mut stop = None;
    let mut skip = if episode { place } else { 0 };
    let selected = place.checked_sub(skip)?;
    // Cursor reads already verify their bound scope and revision. Keep
    // the sequence of later windows internally consistent as well.
    let mut lineage = None;
    'pages: loop {
        if page.titles.is_empty() || skip >= page.titles.len() {
            return None;
        }
        for (index, title) in page.titles.into_iter().enumerate().skip(skip) {
            let next = page.seasons.get(index).copied().flatten();
            if episode
                && let Some(reason) = Season::stop(
                    !titles.is_empty(),
                    title.available,
                    title.gap_from.is_some(),
                )
            {
                stop = Some(reason);
                page.cursor = None;
                break 'pages;
            }
            if episode && season.boundary(next) {
                following = Some(order_bridge::reference(&title.target)?);
                page.cursor = None;
                break 'pages;
            }
            if titles.len() >= MAX_QUEUE_ITEMS {
                return None;
            }
            titles.push(title);
        }
        if parent.is_none() {
            break;
        }
        let Some(cursor) = page.cursor.take() else {
            break;
        };
        let answer = connection.exchange(&cursor).await.ok()?;
        let CatalogData::Children(more) = answer.data else {
            return None;
        };
        let identity = (more.parent, more.scheme, more.revision);
        if lineage.as_ref().is_some_and(|prior| prior != &identity) {
            return None;
        }
        lineage = Some(identity);
        page = Window {
            titles: more.page?.titles,
            seasons: more.cards.into_iter().map(|card| card.season).collect(),
            cursor: answer.next,
        };
        skip = 0;
    }
    let mut order = CatalogLineup::default();
    if !order.insert(titles, false) {
        return None;
    }
    order.choose(selected as u64 + 1)?;
    Some(Arc::new(FirstPage {
        order,
        more: page.cursor,
        launch,
        parent,
        following,
        stop,
    }))
}

pub(in super::super) fn from_visible(
    s: &mut Surface,
    titles: Vec<CatalogTitle>,
    seasons: Vec<Option<u32>>,
    cursor: Option<CatalogCall>,
    place: usize,
    scheme: &str,
) -> Option<Task<DomainMessage>> {
    let (item, mut kind) = parent(s)?;
    if kind != PlayBlockKind::Album {
        kind = if scheme == "story" {
            PlayBlockKind::Story
        } else {
            PlayBlockKind::Season
        };
    }
    let connection = s.connection.clone();
    s.nav.refresh();
    s.reviewing = false;
    s.busy = true;
    s.notice = None;
    let token = s.token();
    Some(Task::perform(
        finish(
            connection,
            Some((item, kind)),
            Window {
                titles,
                seasons,
                cursor,
            },
            place,
            OpenPlayback::Play,
        ),
        move |answer| msg(Message::StartWindow(token, answer)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_autoplay_across_a_gap_but_allow_explicit_episode_starts() {
        assert_eq!(Season::stop(false, true, true), None);
        assert_eq!(
            Season::stop(true, true, true),
            Some(EpisodeBoundary::NumberingGap)
        );
        assert_eq!(
            Season::stop(true, false, false),
            Some(EpisodeBoundary::Unavailable)
        );
        assert_eq!(Season::stop(true, true, false), None);
    }
    #[test]
    fn stop_at_next_season_even_after_a_story_film_on_a_later_page() {
        let mut season = Season::default();
        for next in [None, Some(0), Some(0), None] {
            assert!(!season.boundary(next));
        }
        assert!(season.boundary(Some(1)));
    }
}
