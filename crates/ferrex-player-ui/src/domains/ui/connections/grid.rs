//! The expanded person row shares the Connections panel's modal scope,
//! title hydration and navigation. The drawer owns the first page and the
//! return point, so opening the panel never repeats that read.
use super::*;
use std::collections::HashMap;

pub(super) struct Grid {
    pub films: Vec<credits::Film>,
    pub next: Option<u16>,
    pub pending: Option<Uuid>,
    pub failed: bool,
    pub position: iced::Vector,
    pub scroll_y: f32,
    pages: HashMap<MediaID, u16>,
    restore: Option<(MediaID, u16)>,
}

pub(super) fn show(
    state: &mut State,
    restore: Option<(MediaID, u16)>,
    position: Option<iced::Vector>,
) -> DomainUpdateResult {
    let Some(row) = credits::row(state) else {
        return idle();
    };
    let (Some(person), Some(first), Some(authority)) = (
        row.person(),
        row.all.as_deref(),
        ContentTaskAuthority::capture(state),
    ) else {
        return idle();
    };
    let nav = &state.domains.ui.state.navigation;
    let mut p = Panel::new(Trail {
        authority,
        caller: nav.caller(),
        origin: source(state),
        return_to_sidebar: false,
        section: 0,
        depth: nav.depth(),
        history: vec![],
        cover: None,
        backdrop: None,
        request: ConnectionRequest::new(ConnectionNode::Person(person)),
        focus: 2,
    });
    if !p.on_current_screen(state)
        || state.domains.ui.state.connections.active()
    {
        return idle();
    }
    let position = position.unwrap_or_else(|| {
        iced::Vector::new(
            row.horizontal,
            state.domains.ui.state.background_shader_state.scroll_offset,
        )
    });
    p.page.accepted = true;
    p.page.title = row.title.clone();
    p.grid = Some(Grid {
        films: vec![],
        pages: HashMap::new(),
        pending: None,
        failed: false,
        position,
        scroll_y: 0.,
        next: None,
        restore,
    });
    let task = p.append_credits(state, first, 0);
    state.domains.ui.state.connections.panel = Some(p);
    result(task)
}

impl Panel {
    fn append_credits(
        &mut self,
        state: &State,
        batch: &credits::Batch,
        number: u16,
    ) -> Task<DomainMessage> {
        let Some(grid) = self.grid.as_mut() else {
            return Task::none();
        };
        // A previously drawn More button can become a real poster at the
        // same index. Reject delayed presses from the old set of controls.
        self.nonce = Uuid::new_v4();
        self.page.choices.truncate(grid.films.len() + 2);
        for film in &batch.films {
            if grid.pages.contains_key(&film.link.media_id) {
                continue;
            }
            grid.pages.insert(film.link.media_id, number);
            grid.films.push(film.clone());
            self.page
                .choices
                .push((film.title.clone(), Command::Open(film.link.clone())));
        }
        grid.next = batch.next;
        grid.failed = false;
        if batch.next.is_some() {
            self.page.choices.push(("Load more".into(), Command::More));
        }
        self.trail.focus = self.trail.focus.min(self.page.choices.len() - 1);
        if let Some((key, through)) = grid.restore {
            if let Some(index) =
                grid.films.iter().position(|film| film.link.media_id == key)
            {
                self.trail.focus = index + 2;
            } else if grid.next.is_some_and(|next| next <= through) {
                return self.more_credits(state, false);
            } else {
                self.trail.focus = 2;
            }
            grid.restore = None;
            return self.reveal(state);
        }
        if number == 0 {
            scroll_to_start(SCROLL)
        } else {
            Task::none()
        }
    }

    pub(super) fn more_credits(
        &mut self,
        state: &State,
        retry: bool,
    ) -> Task<DomainMessage> {
        let Some(grid) = &mut self.grid else {
            return Task::none();
        };
        let Some(number) = grid.next else {
            return Task::none();
        };
        if self.loading || grid.pending.is_some() || (grid.failed && !retry) {
            return Task::none();
        }
        let ticket = Uuid::new_v4();
        grid.pending = Some(ticket);
        grid.failed = false;
        let mut request = self.trail.request.clone();
        request.page = number;
        request.expected = authority(state);
        if let Some((label, Command::More)) = self.page.choices.last_mut() {
            *label = "Loading more…".into();
        }
        let read = state.api_service.media_connections(request, None);
        Task::perform(read, move |response| {
            message(Message::Loaded(ticket, response.ok().map(Box::new), false))
        })
    }

    pub(super) fn receive_credits(
        &mut self,
        state: &State,
        response: Option<Box<ConnectionResponse>>,
    ) -> Task<DomainMessage> {
        let Some(grid) = &mut self.grid else {
            return Task::none();
        };
        let (
            Some(number),
            Some(ConnectionNode::Work(origin)),
            ConnectionNode::Person(person),
        ) = (grid.next, self.trail.origin, self.trail.request.source)
        else {
            return Task::none();
        };
        grid.pending = None;
        let Some(page) = response.filter(|value| {
            admitted(state, value)
                && profile::matches(&self.trail.request, value.profile.as_ref())
        }) else {
            grid.failed = true;
            if let Some((label, Command::More)) = self.page.choices.last_mut() {
                *label = "Try again".into();
            }
            return Task::none();
        };
        let batch = page
            .groups
            .iter()
            .find(|g| g.kind == ConnectionKind::Credits)
            .map(|group| {
                credits::Batch::new(
                    group,
                    origin,
                    Some(person),
                    &page.title,
                    number,
                )
            })
            .unwrap_or(credits::Batch {
                films: vec![],
                next: None,
            });
        self.append_credits(state, &batch, number)
    }
}

impl Grid {
    pub fn remember(
        &self,
        state: &mut State,
        index: usize,
        link: &ConnectionLink,
    ) -> bool {
        let Some(film) = index.checked_sub(2).and_then(|i| self.films.get(i))
        else {
            return false;
        };
        if film.link != *link {
            return false;
        }
        let Some(page) = self.pages.get(&link.media_id) else {
            return false;
        };
        credits::remember_grid(state, link.media_id, *page, self.position);
        true
    }

    pub fn interrupt(&mut self) {
        self.restore = None;
    }
}
