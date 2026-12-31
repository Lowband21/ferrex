//! Keep a personal playback order moving past the end of a Browse or
//! episode window. Only fetch a short distance ahead. Each new occurrence
//! must still pass through normal detail, authorization and playback.
use super::*;

enum Source {
    Cursor(CatalogCall),
    Grid {
        library: String,
        query: CatalogGridQuery,
        total: u32,
    },
}

pub(super) struct Following {
    source: Source,
    pending: Option<Uuid>,
    retry: Option<Instant>,
    // The last occurrence that belonged to this order. A manual edit
    // should never be chased by more results from an old query.
    last: u64,
}

impl Following {
    /// The page can be revisited, but a response addressed to the old visit
    /// must never be appended to a restored order.
    pub(super) fn detached(mut self) -> Self {
        self.pending = None;
        self.retry = None;
        self
    }

    pub(super) fn cursor(call: CatalogCall, count: usize) -> Self {
        Self::new(Source::Cursor(call), count)
    }
    pub(super) fn grid(
        library: String,
        mut query: CatalogGridQuery,
        total: u32,
        count: usize,
    ) -> Self {
        // Playback updates the viewer's clock. Keep it pinned only when the
        // result order or membership depends on personal activity. We never
        // reuse the returned cards from this read in Browse.
        if !query.personal_order() {
            query.viewer_revision = None;
        }
        Self::new(
            Source::Grid {
                library,
                query,
                total,
            },
            count,
        )
    }
    fn new(source: Source, count: usize) -> Self {
        Self {
            source,
            pending: None,
            retry: None,
            last: count as u64,
        }
    }

    fn request(&self, session: &CatalogSession) -> Option<CatalogCall> {
        match &self.source {
            Source::Cursor(next) => Some(next.clone()),
            Source::Grid { library, query, .. } => {
                session.grid(library, query).ok()
            }
        }
    }

    fn valid(&self, lineup: &CatalogLineup) -> bool {
        self.last < CatalogLineup::LIMIT as u64
            && lineup.follows_source(self.last)
    }

    fn advance(
        self,
        mut answer: CatalogAnswer,
    ) -> Option<(Vec<CatalogTitle>, Option<Source>)> {
        match self.source {
            Source::Cursor(_) => {
                let page = match answer.data {
                    CatalogData::Children(c) => c.page?,
                    CatalogData::Page(page) if page.grid.is_none() => page,
                    _ => return None,
                };
                Some((page.titles, answer.next.take().map(Source::Cursor)))
            }
            Source::Grid {
                library,
                mut query,
                total,
            } => {
                let CatalogData::Page(page) = answer.data else {
                    return None;
                };
                let grid = page.grid?;
                if page.library != library
                    || Some(page.revision) != query.revision
                    || (query.viewer_revision.is_some()
                        && grid.viewer_revision != query.viewer_revision)
                    || grid.offset != query.offset
                    || grid.total != total
                {
                    return None;
                }
                query.offset = query
                    .offset
                    .checked_add(u32::try_from(page.titles.len()).ok()?)?;
                if query.offset > total || page.titles.is_empty() {
                    return None;
                }
                let next = (query.offset < total).then_some(Source::Grid {
                    library,
                    query,
                    total,
                });
                Some((page.titles, next))
            }
        }
    }
}

pub(super) fn prepare(state: &mut State) -> Task<DomainMessage> {
    if !plays(state)
        || state
            .catalog
            .output()
            .is_none_or(|s| s.sequence.following.is_none() || !s.current(state))
    {
        return Task::none();
    }
    let Some(s) = state.catalog.output_mut() else {
        return Task::none();
    };
    let program = &mut s.sequence;
    let Some(tail) = program.following.as_mut() else {
        return Task::none();
    };
    if tail.pending.is_some()
        || tail.retry.is_some_and(|when| when > Instant::now())
    {
        return Task::none();
    }
    let info = program.lineup.window(0, 0);
    if info.total.saturating_sub(info.index) > 30 {
        return Task::none();
    }
    if !tail.valid(&program.lineup) {
        program.following = None;
        return Task::none();
    }
    let Some(call) =
        s.session.as_ref().and_then(|session| tail.request(session))
    else {
        program.following = None;
        return Task::none();
    };
    let id = Uuid::new_v4();
    tail.pending = Some(id);
    let connection = s.connection.clone();
    Task::perform(
        async move { connection.exchange(&call).await },
        move |reply| msg(Message::Following(id, Box::new(reply))),
    )
}

pub(super) fn received(
    state: &mut State,
    id: Uuid,
    result: Result<CatalogAnswer, HistoryError>,
) -> DomainUpdateResult {
    if !plays(state)
        || !state.catalog.output().is_some_and(|s| s.current(state))
    {
        return none();
    }
    let Some(s) = state.catalog.output_mut() else {
        return none();
    };
    let program = &mut s.sequence;
    if program.following.as_ref().and_then(|t| t.pending) != Some(id) {
        return none();
    }
    let Some(mut tail) = program.following.take() else {
        return none();
    };
    if !tail.valid(&program.lineup) {
        return none();
    }
    let answer = match result {
        Ok(answer) => answer,
        Err(e) if matches!(e.failure, HistoryFailure::Unavailable) => {
            tail.pending = None;
            tail.retry = Some(Instant::now() + Duration::from_secs(10));
            program.following = Some(tail);
            return none();
        }
        Err(e)
            if matches!(
                e.failure,
                HistoryFailure::AccessDenied
                    | HistoryFailure::IdentityChanged
                    | HistoryFailure::Reauthentication
            ) =>
        {
            return done(playback::revoke(state));
        }
        Err(_) => {
            s.notice=Some("The library changed. Reopen the selection to continue past the current queue.".into());
            return none();
        }
    };
    if let Some((titles, next)) = tail.advance(answer)
        && program
            .lineup
            .append_page(titles, Uuid::new_v4().as_u128() as u64)
    {
        let count = program.lineup.window(0, 0).total;
        program.following = next.map(|src| Following::new(src, count as usize));
        if program.expanded
            && !state.catalog.docked
            && !state.interface_mode.is_tenfoot()
        {
            return done(artwork::output(state));
        }
    }
    none()
}

#[cfg(test)]
mod tests {
    use super::super::desktop_tests::{browse, fixture, title};
    use super::*;

    fn songs(start: usize, end: usize) -> Vec<CatalogTitle> {
        (start..end)
            .map(|n| {
                let mut t = title(true, n);
                t.kind = "music.recording".into();
                t
            })
            .collect()
    }
    fn following_page(
        page: &CatalogPage,
        offset: u32,
        viewer: i64,
    ) -> CatalogAnswer {
        let mut p = page.clone();
        let grid = p.grid.as_mut().unwrap();
        grid.offset = offset;
        grid.viewer_revision = Some(viewer);
        let start = offset as usize;
        p.titles = songs(start, (start + 50).min(grid.total as usize));
        grid.cards.truncate(p.titles.len());
        CatalogAnswer {
            data: CatalogData::Page(p),
            next: None,
        }
    }

    #[tokio::test]
    async fn near_the_end_of_a_window_a_docked_queue_extends_once_without_moving_playback()
     {
        let mut state = fixture(true).await;
        browse(&mut state, true);
        let s = state.catalog.surface.as_mut().unwrap();
        s.shelf = "songs";
        let page = s.page.as_mut().unwrap();
        page.titles = songs(0, 50);
        page.grid.as_mut().unwrap().total = 124;
        let page = page.clone();
        let item = page.titles[48].target.item.clone();
        let go = Message::Click(s.token(), Action::PlayTitle(item));
        drop(update(&mut state, go));
        state.domains.player.state.untitled = Some(Untitled::Catalog);
        drop(prepare(&mut state));
        let pending = |state: &State| {
            state
                .catalog
                .output()
                .unwrap()
                .sequence
                .following
                .as_ref()
                .and_then(|f| f.pending)
        };
        let asked = pending(&state).unwrap();
        state.catalog.listening = state.catalog.surface.take();
        state.catalog.docked = true;
        drop(prepare(&mut state));
        assert_eq!(pending(&state), Some(asked));
        state
            .catalog
            .output_mut()
            .unwrap()
            .sequence
            .lineup
            .shuffle(27);
        drop(received(
            &mut state,
            asked,
            Ok(following_page(&page, 50, 5)),
        ));
        drop(received(
            &mut state,
            asked,
            Ok(following_page(&page, 50, 5)),
        ));
        let list = &mut state.catalog.output_mut().unwrap().sequence.lineup;
        assert_eq!(list.window(0, 0).total, 100);
        assert_eq!(list.current().unwrap().number, 49);
        assert!(list.window(0, 0).shuffled);
        assert_eq!(list.upcoming().unwrap().number, 50);
        list.shuffle(94);
        assert!(
            list.window(0, 100)
                .rows
                .iter()
                .map(|row| row.number)
                .eq(1..=100)
        );
        assert_eq!(
            list.advance(false, true),
            Some(page.titles[49].target.clone())
        );
        assert_eq!(list.advance(false, true), Some(title(true, 50).target));
        drop(prepare(&mut state));
        assert_eq!(pending(&state), None);
        let list = &mut state.catalog.output_mut().unwrap().sequence.lineup;
        assert!(list.choose(98).is_some());
        drop(prepare(&mut state));
        let next = pending(&state).unwrap();
        drop(received(
            &mut state,
            next,
            Ok(following_page(&page, 100, 7)),
        ));
        let p = &state.catalog.output().unwrap().sequence;
        assert_eq!(p.lineup.window(0, 0).total, 124);
        assert_eq!(p.lineup.current().unwrap().number, 98);
        assert!(p.following.is_none());
    }

    #[tokio::test]
    async fn editing_or_reordering_a_personal_selection_retires_a_pending_continuation()
     {
        let mut state = fixture(true).await;
        browse(&mut state, true);
        let s = state.catalog.surface.as_mut().unwrap();
        s.shelf = "songs";
        let page = s.page.as_ref().unwrap().clone();
        let mut q = CatalogGridQuery {
            view: "songs".into(),
            sort: "title".into(),
            offset: 50,
            limit: 50,
            revision: Some(page.revision),
            viewer_revision: Some(4),
            ..Default::default()
        };
        let tail = |q| {
            Following::grid(
                page.library.clone(),
                q,
                page.grid.as_ref().unwrap().total,
                50,
            )
        };
        q.activity = Some("favorites".into());
        assert!(
            tail(q.clone())
                .advance(following_page(&page, 50, 5))
                .is_none()
        );
        q.activity = None;
        q.sort = "last_play".into();
        assert!(
            tail(q.clone())
                .advance(following_page(&page, 50, 5))
                .is_none()
        );
        q.sort = "title".into();
        assert!(
            tail(q.clone())
                .advance(following_page(&page, 50, 5))
                .is_some()
        );
        assert!(
            tail(q.clone())
                .advance(following_page(&page, 100, 5))
                .is_none()
        );
        let mut changed = page.clone();
        changed.revision += 1;
        assert!(
            tail(q.clone())
                .advance(following_page(&changed, 50, 5))
                .is_none()
        );
        let p = &mut s.sequence;
        assert!(p.lineup.insert(songs(0, 50), false));
        let mut tail = tail(q);
        let id = Uuid::new_v4();
        tail.pending = Some(id);
        assert!(tail.valid(&p.lineup));
        p.following = Some(tail);
        assert!(p.lineup.enqueue(songs(99, 100), true));
        state.domains.player.state.untitled = Some(Untitled::Catalog);
        drop(received(&mut state, id, Ok(following_page(&page, 50, 5))));
        let p = &state.catalog.output().unwrap().sequence;
        assert_eq!(p.lineup.window(0, 0).total, 51);
        assert!(p.lineup.window(0, 0).can_undo);
        assert!(p.following.is_none());
    }
}
