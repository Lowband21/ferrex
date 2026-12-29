use super::*;
use crate::domains::ui::views::detail::{
    DetailArtwork, DetailCastMember, DetailCastSection, DetailPageModel,
    DetailSection,
};
use crate::domains::ui::views::virtual_carousel::{
    CarouselKey, DetailCarouselOwnerKind,
};
use ferrex_model::details::{CastMember, CrewMember};
use ferrex_presentation::detail_page::SectionKind;
use std::sync::Arc;

/// The provider identifies the person. The section and source position
/// identify the particular job selected on this page, even after reordering.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) struct Portrait {
    pub id: i64,
    pub kind: SectionKind,
    pub index: usize,
}

impl Portrait {
    pub(super) fn above(self, next: Self) -> bool {
        use SectionKind::{Cast, Crew, GuestCast};
        // Same order as the sections in attach().
        matches!(
            (self.kind, next.kind),
            (GuestCast, Cast | Crew) | (Cast, Crew)
        )
    }
}

#[derive(Debug)]
pub(super) struct Person {
    index: usize,
    id: u64,
    name: String,
    role: String,
    art: Option<Uuid>,
    local: Option<Uuid>,
    kind: SectionKind,
}

impl Person {
    fn credits(
        cast: &[CastMember],
        guests: &[CastMember],
        crew: &[CrewMember],
    ) -> Arc<[Self]> {
        let actors = |members: &[CastMember], kind| {
            members
                .iter()
                .enumerate()
                .map(|(index, c)| Self {
                    index,
                    id: c.id,
                    name: c.name.clone(),
                    role: c.character.clone(),
                    art: c.image_id,
                    local: c.person_id,
                    kind,
                })
                .collect::<Vec<_>>()
        };
        let mut people = actors(cast, SectionKind::Cast);
        people.extend(actors(guests, SectionKind::GuestCast));
        people.extend(crew.iter().enumerate().map(|(index, c)| Self {
            index,
            id: c.id,
            name: c.name.clone(),
            role: c.job.clone(),
            art: c.profile_iid,
            local: c.person_id,
            kind: SectionKind::Crew,
        }));
        people.retain(|p| !p.name.trim().is_empty());
        people.into()
    }
}

/// Read the admitted page once per visit. The service expects a TMDB
/// number. A profile image id and a local person UUID only identify art.
pub(super) fn for_title(
    state: &State,
    origin: MediaID,
) -> Option<(Arc<[Person]>, String)> {
    let grant = state.content_access.as_ref()?;
    let media = state.domains.ui.state.repo_accessor.get(&origin).ok()?;
    if media.media_id() != origin {
        return None;
    }
    match media {
        Media::Movie(m)
            if grant.permitted_library_ids.contains(&m.library_id) =>
        {
            Some((
                Person::credits(&m.details.cast, &[], &m.details.crew),
                m.title.to_string(),
            ))
        }
        Media::Series(m)
            if grant.permitted_library_ids.contains(&m.library_id) =>
        {
            Some((
                Person::credits(&m.details.cast, &[], &m.details.crew),
                m.title.to_string(),
            ))
        }
        Media::Episode(m)
            if grant.permitted_library_ids.contains(&m.library_id) =>
        {
            Some((
                Person::credits(
                    &m.details.cast,
                    &m.details.guest_stars,
                    &m.details.crew,
                ),
                m.details.name.to_string(),
            ))
        }
        _ => None,
    }
}

impl Row {
    pub(super) fn portrait_name(&self, chosen: Portrait) -> Option<&str> {
        self.identified(chosen).map(|p| p.name.as_str())
    }
    fn identified(&self, chosen: Portrait) -> Option<&Person> {
        let id = u64::try_from(chosen.id).ok().filter(|&id| id > 0)?;
        // Credits are stored by rail in provider order. A long crew can
        // have hundreds of entries. Avoid a full scan per card on redraw.
        let order = |kind| match kind {
            SectionKind::Cast => 0,
            SectionKind::GuestCast => 1,
            SectionKind::Crew => 2,
            _ => 3,
        };
        let at = self
            .people
            .binary_search_by_key(&(order(chosen.kind), chosen.index), |p| {
                (order(p.kind), p.index)
            })
            .ok()?;
        self.people
            .get(at)
            .filter(|p| p.id == id && p.kind == chosen.kind)
    }
    pub(crate) fn person(&self) -> Option<i64> {
        self.portrait.map(|p| p.id)
    }
    pub(crate) fn position(&self) -> Option<(SectionKind, usize)> {
        self.portrait.map(|p| (p.kind, p.index))
    }
    pub(in crate::domains::ui::connections) fn portrait_details(
        &self,
    ) -> Option<(String, Option<Uuid>)> {
        let person = self.identified(self.portrait?)?;
        let role = match (person.role.trim(), self.work.trim()) {
            ("", _) => String::new(),
            (job, "") => job.to_owned(),
            (job, title) => format!("{job} in {title}"),
        };
        Some((role, person.art.filter(|id| !id.is_nil())))
    }
    // Preserve the native cast carousel's window and image demand. Crew
    // and guests use ordinary detail scrollers on the same page.
    fn carousel(&self, origin: MediaID) -> Option<CarouselKey> {
        match (origin, self.portrait?.kind) {
            (MediaID::Movie(_), SectionKind::Cast) => {
                Some(CarouselKey::DetailCast {
                    owner_kind: DetailCarouselOwnerKind::Movie,
                    owner_id: *origin.as_uuid(),
                })
            }
            _ => None,
        }
    }

    pub(super) fn measure_portrait(
        &self,
        state: &State,
        origin: MediaID,
    ) -> Task<DomainMessage> {
        if self.portrait.is_none() || state.interface_mode.is_tenfoot() {
            return Task::none();
        }
        let strip = self
            .carousel(origin)
            .and_then(|key| state.domains.ui.state.carousel_registry.get(&key))
            .map_or_else(
                || SELECTED_STRIP.into(),
                |vc| vc.scrollable_id.clone(),
            );
        let ticket = self.ticket;
        input_focus::measure_reveal(state, SELECTED_PERSON.into(), strip).map(
            move |m| {
                message(Message::Credit(Event {
                    ticket,
                    action: Action::PortraitVisible(m),
                }))
            },
        )
    }

    pub(super) fn reveal_portrait(
        &self,
        state: &mut State,
        origin: MediaID,
        measurement: RevealMeasurement,
    ) -> Task<DomainMessage> {
        let strip = if let Some(key) = self.carousel(origin)
            && let Some(vc) =
                state.domains.ui.state.carousel_registry.get_mut(&key)
        {
            vc.update_dimensions(measurement.viewport_width);
            vc.set_scroll_x(measurement.x);
            vc.scrollable_id.clone()
        } else {
            SELECTED_STRIP.into()
        };
        measurement.apply_horizontal(state, strip)
    }

    pub(crate) fn pick_at(
        &self,
        id: u64,
        kind: SectionKind,
        index: usize,
    ) -> Option<Message> {
        let next = Portrait {
            id: i64::try_from(id).ok()?,
            kind,
            index,
        };
        self.identified(next)?;
        Some(self.command(if self.portrait == Some(next) {
            Action::Clear
        } else {
            Action::Person(next)
        }))
    }
    pub(crate) fn chosen_at(
        &self,
        id: u64,
        kind: SectionKind,
        index: usize,
    ) -> bool {
        self.portrait.is_some_and(|p| {
            p.kind == kind && p.index == index && u64::try_from(p.id) == Ok(id)
        })
    }

    #[cfg(test)]
    pub(crate) fn pick(&self, id: u64) -> Option<Message> {
        let p = self.people.iter().find(|p| p.id == id)?;
        self.pick_at(id, p.kind, p.index)
    }

    /// Movie Details already has a registered, virtualized cast row. Keep
    /// that ordering and add separate rows for the other available roles.
    pub(crate) fn attach(&self, state: &State, model: &mut DetailPageModel) {
        let visit = current(state);
        let selected = self.person().is_some();
        let title = if selected {
            visit.and_then(|v| v.visible_suggestion(state))
        } else {
            self.visible().then_some(self)
        };
        let painted = visit.and_then(Visit::portrait_row);
        model.credits = Some(Desktop {
            title: title.map(|r| Box::new(r.clone())),
            person: painted.map(|r| Box::new(r.clone())),
            // Give back any extra space at the foot as the viewer scrolls up.
            minimum_scroll: visit.map_or(0., |v| {
                v.minimum_scroll.min(
                    state
                        .domains
                        .ui
                        .state
                        .background_shader_state
                        .scroll_offset,
                )
            }),
        });
        for (kind, label) in [
            (SectionKind::GuestCast, "Guest cast"),
            (SectionKind::Cast, "Cast"),
            (SectionKind::Crew, "Crew"),
        ] {
            if kind == SectionKind::Cast
                && model
                    .sections
                    .iter()
                    .any(|section| matches!(section, DetailSection::Cast(_)))
            {
                continue;
            }
            // Preserve different jobs for the same person. Artwork is shared,
            // but choosing one occurrence never lights up another.
            let members = self
                .people
                .iter()
                .filter(|p| p.kind == kind)
                .map(|p| {
                    let command = self.pick_at(p.id, kind, p.index);
                    let media_uuid = p
                        .art
                        .or(p.local)
                        .unwrap_or_else(|| Uuid::from_u128(u128::from(p.id)));
                    DetailCastMember {
                        id: format!("{:?}:{}:{}", kind, p.index, p.id),
                        name: p.name.clone(),
                        role: (!p.role.trim().is_empty())
                            .then(|| p.role.clone()),
                        artwork: DetailArtwork::Profile {
                            media_uuid,
                            image_id: p.art,
                            alt: format!("{} profile", p.name),
                        },
                        on_press: command.map(Into::into),
                        selected: painted
                            .is_some_and(|r| r.chosen_at(p.id, kind, p.index)),
                    }
                })
                .collect::<Vec<_>>();
            if !members.is_empty() {
                model.sections.push(DetailSection::Cast(DetailCastSection {
                    title: label.to_owned(),
                    carousel_key: None,
                    members,
                    empty_message: None,
                }));
            }
        }
    }
}
