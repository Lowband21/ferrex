//! Owner controls for playlists created in a single library. The ordered
//! page never sends the owner's filter to a reader. Obtain the actual
//! criteria only while editing that source as its current owner.
use super::*;
use crate::domains::ui::{catalog, types::ViewState};
use ferrex_player_api::catalog::{
    CatalogData, CatalogListAction as Edit, CatalogPlaylist,
};
use ferrex_player_kit::{Ink, action, field, label, scroll, space, statement};
use iced::{
    Element, Length,
    widget::{column, container, row},
};

#[derive(Clone)]
pub enum Step {
    Open,
    Change(catalog::ListInput),
    Cancel,
    Delete,
    Confirm(Uuid),
    Save,
    Reply(Box<Result<Reply, &'static str>>),
}

#[derive(Clone)]
pub enum Reply {
    Read(CatalogPlaylist),
    Saved(OrderedCollectionPage),
    Removed,
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Playlist settings")
    }
}

#[derive(Clone)]
pub(super) struct Form {
    original: CatalogPlaylist,
    draft: CatalogPlaylist,
    delete: Option<Uuid>,
    note: Option<&'static str>,
    blocked: bool,
}

impl std::fmt::Debug for Form {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Playlist settings")
            .field("blocked", &self.blocked)
            .finish_non_exhaustive()
    }
}

pub(super) fn allowed(page: &OrderedCollectionPage) -> bool {
    page.library_playlist
        .is_some_and(|source| source.owned && !source.imported)
        && page.access.is_none_or(|a| a.is_owner)
}

fn subject(page: &OrderedCollectionPage) -> Option<CatalogPlaylist> {
    let source = page.library_playlist.filter(|_| allowed(page))?;
    Some(CatalogPlaylist{
        library:source.library.0.to_string(),id:page.collection_id.0.to_string(),
        revision:page.revision.try_into().ok()?,name:page.title.clone(),rule:None,imported:false,
        access:page.access.map(|a|ferrex_player_api::catalog::CatalogPlaylistAccess{
            owner:a.is_owner,smart:a.smart,visibility:a.visibility.as_str().into(),
            shared_progress:a.progress==ferrex_core::api::types::sharing::ChannelProgress::Shared,
            record_listens:a.record_listens,station:a.station.to_string(),
        }),
    })
}

fn restored(key: &CatalogPlaylist, row: &CatalogPlaylist) -> bool {
    row.id == key.id
        && row.library == key.library
        && row.revision == key.revision
        && row.access == key.access
        && row.name == key.name
        && row.editable()
        && row.rule.is_some()
}

impl Form {
    fn new(list: CatalogPlaylist) -> Self {
        Self {
            original: list.clone(),
            draft: list,
            delete: None,
            note: None,
            blocked: false,
        }
    }
    fn save(&self) -> Option<Edit> {
        if self.blocked || self.delete.is_some() || !self.original.editable() {
            return None;
        }
        let name = self.draft.name.trim().to_owned();
        if name.is_empty()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            return None;
        }
        if let Some(mut rule) = self.draft.rule.clone() {
            rule.query = rule.query.trim().to_owned();
            if catalog::playlist_field(
                self.original.access.is_none(),
                &rule.view,
            ) && rule.query.is_empty()
            {
                return None;
            }
            if self.original.rule.as_ref() != Some(&rule) {
                return Some(Edit::ReviseRule {
                    list: self.original.clone(),
                    name,
                    rule,
                });
            }
        }
        (name != self.original.name).then(|| Edit::Rename {
            list: self.original.clone(),
            name,
        })
    }

    fn edit(&mut self, step: Step) -> Option<Edit> {
        if self.blocked {
            return None;
        }
        self.note = None;
        if let Some(ticket) = self.delete {
            return match step {
                Step::Confirm(id)
                    if id == ticket && self.original.editable() =>
                {
                    self.delete = None;
                    Some(Edit::Delete {
                        list: self.original.clone(),
                    })
                }
                Step::Cancel => {
                    self.delete = None;
                    None
                }
                _ => None,
            };
        }
        match step {
            Step::Delete => self.delete = Some(Uuid::new_v4()),
            Step::Save | Step::Change(catalog::ListInput::Smart) => {
                return self.save();
            }
            Step::Change(catalog::ListInput::Name(v))
                if v.len() <= 256 && !v.chars().any(char::is_control) =>
            {
                self.draft.name = v
            }
            Step::Change(input) => {
                if let Some(rule) = self.draft.rule.as_mut() {
                    catalog::change_rule(
                        self.original.access.is_none(),
                        rule,
                        input,
                    );
                }
            }
            _ => {}
        }
        None
    }
}

fn current(state: &State, id: CollectionId) -> bool {
    matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if id==collection_id)
}

pub(super) fn update(
    state: &mut State,
    id: CollectionId,
    visit: Uuid,
    step: Step,
) -> DomainUpdateResult {
    let none = || DomainUpdateResult::task(Task::none());
    let visible = current(state, id);
    if visit.is_nil()
        || !collections_tab(state)
            .and_then(|t| t.workspaces.get(&id))
            .map(|w| &w.ordered)
            .is_some_and(|e| {
                e.visit == visit
                    && e.active
                    && !e.editing
                    && e.retry.is_none()
                    && e.edits.is_empty()
                    && e.authority.as_ref().is_some_and(|a| a.is_current(state))
                    && e.base
                        .as_ref()
                        .is_some_and(|p| p.collection_id == id && allowed(p))
            })
    {
        return none();
    }
    if let Step::Reply(result) = step {
        let e = editor(state, id);
        if !e.busy {
            return none();
        }
        e.busy = false;
        match *result {
            Ok(Reply::Read(row)) => {
                e.settings = Some(Form::new(row));
                e.visit = Uuid::new_v4();
            }
            Ok(Reply::Saved(page)) => {
                e.settings = None;
                e.install(page);
                return DomainUpdateResult::task(Task::batch([
                    refresh_directory(state),
                    super::super::start_collections_refresh(state),
                ]));
            }
            Ok(Reply::Removed) => {
                let tab = collections_tab_mut(state);
                tab.workspaces.remove(&id);
                tab.detail_states.remove(&id);
                let mut out = if visible {
                    choose(state, vec![], false, vec![], false)
                } else {
                    none()
                };
                out.task = Task::batch([
                    out.task,
                    super::super::start_collections_refresh(state),
                    if visible {
                        Task::none()
                    } else {
                        refresh_directory(state)
                    },
                ]);
                return out;
            }
            Err(why) => {
                if let Some(form) = e.settings.as_mut() {
                    form.blocked = true;
                    form.note = Some(why)
                } else {
                    e.note = Some(why.into());
                }
            }
        }
        return none();
    }
    if !visible {
        return none();
    }
    let pair = catalog::order_bridge::session_pair(state);
    let e = editor(state, id);
    if e.busy {
        return none();
    }
    let Some(page) = e.base.as_ref() else {
        return none();
    };
    let Some(key) = subject(page) else {
        return none();
    };
    let Some(session) = e.session.clone() else {
        return none();
    };
    let command = if matches!(step, Step::Open) {
        if e.settings.is_some() || e.tools != Some(Tools::More) {
            return none();
        }
        e.note = None;
        if page.library_playlist.is_some_and(|v| !v.smart) {
            e.settings = Some(Form::new(key));
            e.visit = Uuid::new_v4();
            return none();
        }
        Edit::Read { list: key.clone() }
    } else {
        let Some(form) = e.settings.as_mut() else {
            return none();
        };
        if matches!(step, Step::Cancel) && form.delete.is_none() {
            let reload = form.blocked;
            e.settings = None;
            e.visit = Uuid::new_v4();
            return if reload {
                open(state, id, None, None)
            } else {
                none()
            };
        }
        let Some(action) = form.edit(step) else {
            return none();
        };
        action
    };
    let Some((catalog, connection)) = pair else {
        e.settings = None;
        e.note = Some(
            "Reconnect to this library to change playlist settings.".into(),
        );
        return none();
    };
    let read = matches!(&command, Edit::Read { .. });
    let delete = matches!(&command, Edit::Delete { .. });
    let Ok(call) = catalog.playlists(&key.library, command) else {
        if let Some(form) = e.settings.as_mut() {
            form.note = Some("Check the playlist name and filters.");
        } else {
            e.note = Some("Reload the playlist to check your access.".into());
        }
        return none();
    };
    e.busy = true;
    let task = Task::perform(
        async move {
            let answer=connection.exchange(&call).await.map_err(|error|match error.delivery{
            Delivery::Uncertain=>"Save could not be confirmed. Reload to check the latest version.",
            _=>"The playlist could not be updated. Reload to check your access and the latest version.",
        })?;
            let CatalogData::Playlists(data) = answer.data else {
                return Err(
                    "Unexpected playlist reply. Reload to check the saved version.",
                );
            };
            if read {
                let list=data.lists.into_iter().next().filter(|row|restored(&key,row))
                .ok_or("The source changed. Reload to see the latest playlist.")?;
                return Ok(Reply::Read(list));
            }
            if delete {
                return Ok(Reply::Removed);
            }
            let page=session.ordered(id).await.map_err(|_|"The changes were saved. Reload to see the updated playlist.")?;
            Ok(Reply::Saved(page))
        },
        move |result| {
            done(Action::Settings(
                id,
                visit,
                Box::new(Step::Reply(Box::new(result))),
            ))
        },
    );
    DomainUpdateResult::task(guarded_collection_task(
        state,
        CollectionOperation::Ordered(id),
        task,
    ))
}

pub(super) fn view<'a>(
    state: &'a State,
    id: CollectionId,
    e: &'a Editor,
    form: &'a Form,
) -> Element<'a, UiMessage> {
    let kit = &state.domains.ui.state.size_provider.kit();
    let gap = kit.px(space::SMALL);
    let token = e.visit;
    let cmd = move |step| message(Action::Settings(id, token, Box::new(step)));
    let locked = e.busy || form.blocked;
    let cancel = action(kit, if form.blocked { "Reload" } else { "Cancel" })
        .bare()
        .id("playlist-settings-cancel")
        .on_press_maybe((!e.busy).then(|| cmd(Step::Cancel)));
    let mut panel = column![
        statement(kit, &form.original.name)
            .note("Playlist settings", Ink::Dim)
            .wide()
    ]
    .spacing(gap);
    if let Some(ticket) = form.delete {
        panel=panel.push(ferrex_player_kit::attention(kit,"Delete this playlist?",
            "Everyone will lose access to the playlist. The media stays in the library."))
            .push(row![cancel,action(kit,"Delete playlist").danger().id("playlist-delete-confirm")
                .on_press_maybe((!locked).then(||cmd(Step::Confirm(ticket))))].spacing(gap).wrap());
    } else {
        panel = panel.push(label(kit, "Name").strong()).push(
            field::text(kit, &form.draft.name)
                .id("playlist-settings-name")
                .locked(locked)
                .on_input(move |v| {
                    cmd(Step::Change(catalog::ListInput::Name(v)))
                })
                .width(Length::Fill),
        );
        if let Some(rule) = &form.draft.rule {
            panel = panel.push(catalog::playlist_fields(
                kit,
                form.original.access.is_none(),
                rule,
                locked,
                move |input| cmd(Step::Change(input)),
            ));
            panel=panel.push(label(kit,"Current groups keep their order. New starts use the saved rules.")
                .ink(Ink::Soft).lines(3));
        }
        if let Some(why) = form.note {
            panel = panel.push(label(kit, why).lines(4));
        }
        panel = panel.push(
            row![
                action(kit, "Save changes")
                    .id("playlist-settings-save")
                    .lead()
                    .on_press_maybe(
                        (!locked && form.save().is_some())
                            .then(|| cmd(Step::Save))
                    ),
                cancel,
                action(kit, "Delete playlist…")
                    .danger()
                    .id("playlist-delete")
                    .on_press_maybe((!locked).then(|| cmd(Step::Delete))),
            ]
            .spacing(gap)
            .wrap(),
        );
    }
    let inner = container(panel)
        .max_width(kit.px(660.))
        .padding(kit.px(space::EDGE));
    scroll(kit, container(inner).center_x(Length::Fill))
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_player_api::catalog::CatalogRule;
    fn list() -> CatalogPlaylist {
        CatalogPlaylist {
            library: Uuid::new_v4().to_string(),
            id: Uuid::new_v4().to_string(),
            revision: 7,
            name: "Late nights".into(),
            access: None,
            imported: false,
            rule: None,
        }
    }
    #[test]
    fn staged_names_and_fresh_confirmations_are_bound_to_one_visit() {
        let mut form = Form::new(list());
        assert!(form.save().is_none());
        let change = |s: &str| Step::Change(catalog::ListInput::Name(s.into()));
        form.edit(change("   "));
        assert!(form.save().is_none());
        form.edit(change("  Prelude  "));
        assert!(
            matches!(form.save(),Some(Edit::Rename{name,list}) if name=="Prelude" && list.revision==7)
        );
        form.edit(Step::Delete);
        assert!(form.save().is_none());
        let expired = form.delete.unwrap();
        form.edit(Step::Cancel);
        form.edit(Step::Delete);
        assert!(form.edit(Step::Confirm(expired)).is_none());
        let current = form.delete.unwrap();
        assert!(
            matches!(form.edit(Step::Confirm(current)),Some(Edit::Delete{list}) if list.revision==7)
        );
        assert!(form.edit(Step::Confirm(current)).is_none());
    }
    #[test]
    fn a_saved_anime_filter_never_borrows_the_music_browser() {
        let mut source = list();
        source.rule = Some(CatalogRule {
            view: "studios".into(),
            query: "Plant".into(),
            minimum_rating: 3,
            favorites_only: false,
            unplayed_only: true,
        });
        let mut form = Form::new(source.clone());
        form.edit(Step::Change(catalog::ListInput::Source("labels")));
        assert!(form.save().is_none());
        form.edit(Step::Change(catalog::ListInput::Source("cast")));
        assert!(form.save().is_none());
        form.edit(Step::Change(catalog::ListInput::Match("Performer".into())));
        assert!(
            matches!(form.save(),Some(Edit::ReviseRule{list,rule,..}) if list==source && rule.view=="cast" && rule.minimum_rating==3)
        );
        assert!(restored(&source, &source));
        source.revision += 1;
        assert!(!restored(&source, &form.original));
    }
}
