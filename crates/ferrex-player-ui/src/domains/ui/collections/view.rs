//! What a collection says about itself, and the dialogs for making one.
use super::{
    CollectionsMessage as M,
    model::CollectionLibraryInput,
    state::{BrowseSaveDraft, BrowseSavePhase as P, CollectionWorkspace},
};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{
        messages::UiMessage, shell_ui::Scope, tabs::CollectionMediaScopeChoice,
        types::ViewState, widgets::optional_modal_scope,
    },
    state::State,
};
use ferrex_player_kit::{
    Kit, action, choice, dialog, dialog::Dialog, field, over,
};
use iced::{Element, Length, widget::container};

impl CollectionWorkspace {
    /// Local view changes perform no reads, inference or membership mutation.
    pub fn library_input(&self) -> Option<CollectionLibraryInput<'_>> {
        let published = self.published.as_ref()?;
        let (definition, members) = match &self.draft {
            Some(draft) => (&draft.definition, &draft.members),
            None => (&published.detail, &published.members),
        };
        let (members, query, order) = self.candidates.as_ref().map_or(
            (members, self.view.title_query.as_str(), self.view.order),
            // Candidate rows are admitted server matches, including fuzzy/token matches.
            |c| (&c.rows, "", c.order),
        );
        let rows = self.projected_rows(members, query, order);
        Some(CollectionLibraryInput {
            definition,
            rows,
            total_members: members.len()
                + if self.candidates.is_some() {
                    0
                } else {
                    self.draft.as_ref().map_or_else(
                        || {
                            self.edit_source.as_ref().map_or(0, |s| {
                                s.items.len().saturating_sub(members.len())
                            })
                        },
                        |d| d.restricted_count,
                    )
                },
            complete: published.complete,
            editing: self.is_editing(),
            can_reorder: self.is_editing()
                && !self.draft_is_stale()
                && self.view.permits_reorder()
                && self.candidates.is_none(),
        })
    }
}

impl CollectionWorkspace {
    pub(crate) fn context_text(&self) -> Option<String> {
        if self.write.as_ref().is_some_and(|w| {
            matches!(w.phase, super::authoring::CollectionWritePhase::Unknown)
        }) {
            return Some(
                "Save result unknown · Check the original Save".into(),
            );
        }
        if let Some(c) = &self.candidates {
            return Some(format!(
                "{}Choose a title · Search for more titles",
                if c.staged {
                    if self.draft.as_ref().is_some_and(|d| d.is_live()) {
                        "Pin staged · "
                    } else {
                        "Add staged · "
                    }
                } else {
                    ""
                }
            ));
        }
        if let Some(d) = &self.draft {
            return Some(if d.is_live() {
                if d.actions.is_empty() {
                    format!(
                        "Current titles · {} at edit start",
                        d.observation
                            .as_ref()
                            .map_or(d.base.members.len(), |o| o.member_count)
                    )
                } else {
                    "Current titles · Titles update after Save".into()
                }
            } else {
                "Changes not saved".into()
            });
        }
        self.saved_context.as_ref().map(|s| match s.status {
            super::readback::ReadbackStatus::Updating => {
                "Saved. Updating titles… · Current titles".into()
            }
            super::readback::ReadbackStatus::Matched => {
                format!("Saved · {} titles", s.receipt.member_count)
            }
            super::readback::ReadbackStatus::Later => {
                "Current titles · Updated since this Save".into()
            }
            super::readback::ReadbackStatus::Unavailable => {
                "Save completed. Collection unavailable.".into()
            }
        })
    }
}

/// Shows what has to be dealt with first over the page: saving what Browse or
/// Search shows as a collection, or making an empty one. The page keeps its
/// place and the keyboard while a dialog comes and goes.
pub(crate) fn compose<'a>(
    state: &'a State,
    page: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let save = browse_save_view(state);
    let page = optional_modal_scope(
        page,
        save.map(|dialog| dialog.map(DomainMessage::Ui)),
        move |key, modifiers, repeat, composing| {
            browse_save_key(state, key, modifiers, repeat, composing)
                .map(|message| DomainMessage::Ui(message.into()))
        },
    );
    over(page, new_collection(state))
}

/// The dialog that saves what Browse or Search shows. Tab and the remote
/// control find what can be pressed in it by its name.
pub fn browse_save_view(state: &State) -> Option<Element<'_, UiMessage>> {
    if !super::authoring::browse_save_visible(state) {
        return None;
    }
    let draft = super::collections_tab(state)?.browse_save.as_ref()?;
    let kit = &state.domains.ui.state.size_provider.kit();
    let dialog = Element::from(browse_save(kit, draft));
    let dialog = container(dialog).id("collection-browse-modal-content");
    Some(dialog.into())
}

fn browse_save<'a>(
    kit: &Kit,
    draft: &'a BrowseSaveDraft,
) -> Dialog<'a, UiMessage> {
    let send = |word: &'static str, id: &'static str, message: M| {
        action(kit, word).id(id).on_press(message.into())
    };
    let leave =
        |word| send(word, "collection-browse-close", M::CancelBrowseSave);
    let ask = dialog(kit, "Save as collection", M::CancelBrowseSave.into())
        .problem(draft.error.as_deref())
        .width(520.0);
    let what = format!(
        "{}\nUpdates as library matches change.",
        browse_scope_summary(&draft.input)
    );
    let name = draft.title.as_str();
    match &draft.phase {
        P::Loading => ask
            .waits("Checking this collection…")
            .action(leave("Close")),
        P::Ready { .. } => {
            let input = field::text(kit, name)
                .id("collection-browse-name")
                .on_input(|name| M::BrowseSaveTitleChanged(name).into())
                .on_submit(M::SubmitBrowseSave.into());
            let named = !name.trim().is_empty();
            let save = action(kit, "Save collection")
                .lead()
                .id("collection-browse-save")
                .on_press_maybe(named.then(|| M::SubmitBrowseSave.into()));
            ask.say(what)
                .push(field::named(kit, "Name", input))
                .action(leave("Cancel"))
                .action(save)
                .starts_on("collection-browse-name")
        }
        P::Submitting { .. } => ask
            .note(name)
            .say(what)
            .waits(if draft.checking_result {
                "Checking result…"
            } else {
                "Saving…"
            })
            .say("You can close this window and check the result later.")
            .action(leave("Close")),
        P::Unknown { .. } => {
            let check = send(
                "Check result",
                "collection-browse-check",
                M::CheckBrowseSaveResult,
            );
            let ask = ask
                .note(name)
                .say(what)
                .say("Save still isn’t confirmed.")
                .action(leave("Close"))
                .action(check);
            // Nobody saves twice before looking whether the first try worked.
            if !draft.result_checked {
                return ask;
            }
            let again = send(
                "Retry original Save",
                "collection-browse-retry",
                M::RetryBrowseSaveOriginal,
            );
            ask.say("Retry the original Save, or check its result again.")
                .action(again.lead())
        }
        P::Saved(receipt) if receipt.available => {
            let open = send(
                "View collection",
                "collection-browse-open",
                M::OpenBrowseSaved,
            );
            ask.note(name)
                .done("Collection saved.")
                .action(leave("Close"))
                .action(open.lead())
        }
        P::Saved(_) => ask
            .note(name)
            .say("Save confirmed. This collection is no longer available.")
            .action(leave("Close")),
        P::Failed(why) => ask
            .say("Nothing was saved.")
            .problem(Some(why.as_str()))
            .action(leave("Close")),
    }
}

/// The dialog that makes an empty collection, on the page with all of them.
/// Couch mode does not offer it.
fn new_collection(state: &State) -> Option<Dialog<'_, DomainMessage>> {
    let ui = &state.domains.ui.state;
    let form = &super::collections_tab(state)?.create_form;
    let here = !state.interface_mode.is_tenfoot()
        && matches!(ui.view, ViewState::Library)
        && matches!(ui.scope, Scope::Collections);
    if !here || !form.is_open {
        return None;
    }
    let kit = &ui.size_provider.kit();
    let send = |message: M| DomainMessage::Ui(message.into());
    let name = field::text(kit, &form.title)
        .id("collection-title")
        .on_input(move |name| send(M::CreateTitleChanged(name)))
        .on_submit(send(M::SubmitCreate));
    let about = field::text(kit, &form.description)
        .id("collection-description")
        .on_input(move |words| send(M::CreateDescriptionChanged(words)))
        .on_submit(send(M::SubmitCreate));
    let kinds = CollectionMediaScopeChoice::OPTIONS;
    let kinds = kinds.map(|kind| (kind, kind.label()));
    let kinds = choice(kit, kinds, Some(&form.media_scope), move |kind| {
        send(M::CreateScopeChanged(kind))
    });
    let cancel = action(kit, "Cancel")
        .id("collection-cancel")
        .on_press(send(M::ToggleCreateForm));
    let create = action(kit, "Create collection")
        .lead()
        .busy(form.submitting)
        .id("collection-create")
        .on_press(send(M::SubmitCreate));
    let kinds = kinds.id("collection-scope").width(Length::Fill);
    let ask = dialog(kit, "New collection", send(M::ToggleCreateForm))
        .note("Starts empty")
        .push(field::named(kit, "Name", name))
        .push(field::named(kit, "Description, optional", about))
        .push(field::named(kit, "Include", kinds))
        .problem(form.error.as_deref())
        .action(cancel)
        .action(create)
        .starts_on("collection-title");
    Some(ask)
}

/// Root routes only modal navigation keys here. Text/IME and focused action
/// activation stay with their native widget; Enter never activates two controls.
pub fn browse_save_key(
    state: &State,
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
    repeat: bool,
    composing: bool,
) -> Option<M> {
    use iced::keyboard::{Key, key::Named};
    if !super::authoring::browse_save_visible(state)
        || repeat
        || composing
        || modifiers.control()
        || modifiers.alt()
        || modifiers.logo()
    {
        return None;
    }
    match key {
        Key::Named(Named::Escape) => Some(M::CancelBrowseSave),
        Key::Named(Named::Tab) => {
            Some(M::BrowseSaveFocusNext(modifiers.shift()))
        }
        _ => None,
    }
}

/// Summary of the immutable applied input, never the current Browse controls.
fn browse_scope_summary(
    input: &ferrex_player_api::collection_authoring::BrowseCollectionInput,
) -> String {
    use ferrex_core::query::types::{MediaTypeFilter, SortBy, SortOrder};
    use ferrex_player_api::collection_authoring::BrowseCollectionInput;
    let (
        media,
        genres,
        parental,
        years,
        ratings,
        resolution,
        watch,
        search,
        sort,
        order,
        advanced,
    ) = match input {
        BrowseCollectionInput::LibraryControls { filters, .. } => (
            filters.media_type,
            &filters.genres,
            &filters.content_ratings,
            filters.year_range,
            filters.rating_range,
            filters.resolution_range,
            filters.watch_status.clone(),
            filters.search.clone(),
            filters.sort.unwrap_or(SortBy::Title),
            filters.order.unwrap_or(SortOrder::Ascending),
            false,
        ),
        BrowseCollectionInput::Expression { query } => (
            query.filters.media_type,
            &query.filters.genres,
            &query.filters.content_ratings,
            query.filters.year_range,
            query.filters.rating_range,
            query.filters.resolution_range,
            query.filters.watch_status.clone(),
            query.search.as_ref().map(|s| s.text.clone()),
            query.sort.primary,
            query.sort.order,
            query.expression.is_some(),
        ),
    };
    let mut parts = vec![
        match media {
            Some(MediaTypeFilter::Movie) => "Movies",
            Some(MediaTypeFilter::Series) => "Series",
            Some(MediaTypeFilter::Season) => "Seasons",
            Some(MediaTypeFilter::Episode) => "Episodes",
            None => "All media",
        }
        .to_owned(),
    ];
    parts.extend(genres.iter().cloned());
    if !parental.is_empty() {
        parts.push(format!("Parental rating {}", parental.join(" / ")));
    }
    if let Some(v) = years {
        parts.push(format!("{}–{}", v.min, v.max));
    }
    if let Some(v) = ratings {
        parts.push(format!(
            "Rating {:.1}–{:.1}",
            v.min as f32 / 10.0,
            v.max as f32 / 10.0
        ));
    }
    if let Some(v) = resolution {
        parts.push(format!("{}–{}p", v.min, v.max));
    }
    if let Some(v) = watch {
        parts.push(match v {
            ferrex_core::domain::watch::WatchStatusFilter::Unwatched => "Unwatched".into(),
            ferrex_core::domain::watch::WatchStatusFilter::InProgress => "In progress".into(),
            ferrex_core::domain::watch::WatchStatusFilter::Completed => "Watched".into(),
            ferrex_core::domain::watch::WatchStatusFilter::RecentlyWatched {days} => format!("Watched in the last {days} days"),
        });
    }
    if let Some(v) = search.filter(|v| !v.is_empty()) {
        parts.push(format!("Search: {v}"));
    }
    if advanced {
        parts.push("Applied advanced filters".into());
    }
    let field = match sort {
        SortBy::Title => "Title",
        SortBy::DateAdded => "Date added",
        SortBy::CreatedAt => "Created",
        SortBy::ReleaseDate => "Release date",
        SortBy::LastWatched => "Last watched",
        SortBy::WatchProgress => "Watch progress",
        SortBy::Rating => "Rating",
        SortBy::Runtime => "Runtime",
        SortBy::Popularity => "Popularity",
        SortBy::Bitrate => "Bitrate",
        SortBy::FileSize => "File size",
        SortBy::ContentRating => "Parental rating",
        SortBy::Resolution => "Resolution",
    };
    parts.push(format!(
        "{field} · {}",
        crate::domains::ui::widgets::sort_option::direction_summary(
            sort, order
        )
    ));
    parts.join(" · ")
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
