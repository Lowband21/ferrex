//! About is a separate read above the current credit and its films.
use super::*;

pub(super) struct Inline {
    pub ticket: Uuid,
    pub role: String,
    pub image: Option<Uuid>,
}

/// Keep the regular panel controller for modality, keyboard handling,
/// permission checks and closing. The first view is already on screen.
pub(super) fn show_inline(state: &mut State) -> DomainUpdateResult {
    let nav = &state.domains.ui.state.navigation;
    let Some(row) = credits::row(state) else {
        return idle();
    };
    let Some(person) =
        row.profile.as_ref().filter(|p| Some(p.id) == row.person())
    else {
        return idle();
    };
    let Some(read) = person.about.clone() else {
        return idle();
    };
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return idle();
    };
    let Some((role, image)) = row.portrait_details() else {
        return idle();
    };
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
        request: ConnectionRequest::new(ConnectionNode::Person(person.id)),
        focus: 0,
    });
    if !p.on_current_screen(state) {
        return idle();
    }
    p.page.title = row.title.clone();
    p.page.profile = Some(person.clone());
    p.inline = Some(Inline {
        ticket: row.ticket,
        role,
        image,
    });
    let task = p.open_profile(state, read);
    if p.about.is_some() {
        state.domains.ui.state.connections.panel = Some(p);
    }
    result(task)
}

pub(super) fn summary(person: &ConnectionProfile) -> String {
    let age = person.age.map(|years| {
        if person.died.is_some() {
            format!("Died aged {years}")
        } else {
            format!("Age {years}")
        }
    });
    match (age, &person.birthplace) {
        (Some(years), Some(place)) => format!("{years} · {place}"),
        (None, Some(place)) => format!("Born in {place}"),
        (Some(years), None) => years,
        (None, None) => {
            let count = count(person.title_count);
            person
                .department
                .as_ref()
                .map_or_else(|| count.clone(), |d| format!("{d} · {count}"))
        }
    }
}

pub(super) fn count(n: usize) -> String {
    if n == 1 {
        "1 title in your library".into()
    } else {
        format!("{n} titles in your library")
    }
}

pub(super) fn matches(
    request: &ConnectionRequest,
    person: Option<&ConnectionProfile>,
) -> bool {
    let Some(person) = person else {
        return request.view != ConnectionView::Profile;
    };
    if person.id <= 0
        || request.source != ConnectionNode::Person(person.id)
        || request.other.is_some()
    {
        return false;
    }
    if request.view == ConnectionView::Profile {
        return person.about.is_none();
    }
    person.about.as_ref().is_some_and(|about| {
        about.view == ConnectionView::Profile
            && about.source == request.source
            && about.other.is_none()
    })
}

pub(super) struct About {
    pub id: Uuid,
    pub status: Status,
    pub titles: Vec<String>,
}
pub(super) enum Status {
    Reading,
    Failed,
    Ready(Option<String>),
}

impl Panel {
    pub(super) fn open_profile(
        &mut self,
        state: &State,
        mut request: ConnectionRequest,
    ) -> Task<DomainMessage> {
        if self.page.profile.as_ref().and_then(|p| p.about.as_ref())
            != Some(&request)
        {
            return Task::none();
        }
        let id = Uuid::new_v4();
        self.about = Some(About {
            id,
            status: Status::Reading,
            titles: vec![],
        });
        self.motion = None;
        request.expected = authority(state);
        Task::perform(
            state.api_service.media_connections(request, None),
            move |response| {
                message(Message::Loaded(id, response.ok().map(Box::new), false))
            },
        )
    }

    /// Ignore presses on the dimmed page. A closing sheet drops its nonce,
    /// so a late answer cannot update the next selection or the next visit.
    pub(super) fn profile_event(
        &mut self,
        state: &State,
        event: Message,
    ) -> Task<DomainMessage> {
        let Some(about) = &mut self.about else {
            return Task::none();
        };
        match event {
            Message::Loaded(id, response, false)
                if id == about.id
                    && matches!(about.status, Status::Reading) =>
            {
                about.status = Status::Failed;
                if let Some(preview) = &mut self.page.profile
                    && let Some(query) = &preview.about
                    && let Some(reply) = response.filter(|r| {
                        admitted(state, r) && matches(query, r.profile.as_ref())
                    })
                    && let Some(mut full) = reply.profile
                {
                    let mut unique = std::collections::HashSet::new();
                    about.titles = reply
                        .groups
                        .into_iter()
                        .filter(|g| g.kind == ConnectionKind::Credits)
                        .flat_map(|g| g.items)
                        .filter_map(|c| {
                            let id = c.open?.media_id;
                            (unique.insert(id) && !c.title.trim().is_empty())
                                .then_some(c.title)
                        })
                        .take(6)
                        .collect();
                    about.status = Status::Ready(full.biography.take());
                    full.about = preview.about.take();
                    *preview = full;
                }
            }
            Message::Move(
                direction @ (SpatialDirection::Up | SpatialDirection::Down),
            ) => {
                let sign = if direction == SpatialDirection::Up {
                    -1.
                } else {
                    1.
                };
                return iced::widget::operation::scroll_by(
                    scroll_id(about.id),
                    iced::widget::scrollable::AbsoluteOffset {
                        x: 0.,
                        y: sign * state.window_size.height * 0.44,
                    },
                );
            }
            Message::DismissProfile(id) if id == about.id => self.about = None,
            Message::Activate | Message::Back => self.about = None,
            _ => {}
        }
        Task::none()
    }
}

pub(super) fn scroll_id(id: Uuid) -> Id {
    Id::from(format!("person-profile-{id}"))
}
