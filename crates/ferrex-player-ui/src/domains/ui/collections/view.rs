use super::{
    model::{CollectionLibraryInput, CollectionViewOrder},
    state::CollectionWorkspace,
};

impl CollectionWorkspace {
    /// Local view changes perform no reads, inference or membership mutation.
    pub fn library_input(&self) -> Option<CollectionLibraryInput<'_>> {
        let published = self.published.as_ref()?;
        let (definition, members) = match &self.draft {
            Some(draft) => (&draft.definition, &draft.members),
            None => (&published.detail, &published.members),
        };
        let query = self.view.title_query.trim().to_lowercase();
        let mut rows: Vec<_> = members
            .iter()
            .filter(|member| member.title.to_lowercase().contains(&query))
            .collect();
        match self.view.order {
            CollectionViewOrder::Saved => {}
            CollectionViewOrder::TitleAscending => {
                rows.sort_by_key(|member| member.title.to_lowercase())
            }
            CollectionViewOrder::TitleDescending => {
                rows.sort_by_key(|member| {
                    std::cmp::Reverse(member.title.to_lowercase())
                })
            }
        }
        Some(CollectionLibraryInput {
            definition,
            rows,
            total_members: members.len()
                + self.draft.as_ref().map_or_else(
                    || {
                        self.edit_source.as_ref().map_or(0, |s| {
                            s.items.len().saturating_sub(members.len())
                        })
                    },
                    |d| d.restricted_count,
                ),
            complete: published.complete,
            editing: self.is_editing(),
            can_reorder: self.is_editing()
                && !self.draft_is_stale()
                && self.view.permits_reorder()
                && self
                    .draft
                    .as_ref()
                    .is_some_and(|draft| draft.restricted_count == 0),
        })
    }
}

pub use crate::domains::ui::widgets::keyboard_action::keyboard_action;

/// Root supplies the modal backdrop and traps pointer input; this is its content.
pub fn browse_save_view(
    state: &crate::state::State,
) -> Option<iced::Element<'_, crate::domains::ui::messages::UiMessage>> {
    use super::{CollectionsMessage as M, state::BrowseSavePhase as P};
    use crate::domains::ui::theme;
    use iced::widget::{
        button, column, container, row, scrollable, text, text_input,
    };
    if !super::authoring::browse_save_visible(state) {
        return None;
    }
    let draft = super::collections_tab(state)?.browse_save.as_ref()?;
    let close = keyboard_action(
        button("Close")
            .style(theme::Button::Secondary.style())
            .on_press(M::CancelBrowseSave.into()),
        M::CancelBrowseSave.into(),
        state.domains.ui.state.size_provider.scale,
    );
    let mut content = column![text("Save as collection").size(24)].spacing(16);
    if let Some(error) = &draft.error {
        content = content.push(text(error));
    }
    match &draft.phase {
        P::Loading => content=content.push(text("Checking this collection…")).push(close),
        P::Ready {preview,..} => {
            let mut save=button("Save collection").style(theme::Button::Primary.style());
            if !draft.title.trim().is_empty() {save=save.on_press(M::SubmitBrowseSave.into());}
            let save:iced::Element<'_,_>=if draft.title.trim().is_empty() {save.into()} else {keyboard_action(save,M::SubmitBrowseSave.into(), state.domains.ui.state.size_provider.scale)};
            content=content.push(text(format!("{} matching titles. This collection follows the applied Browse filters.",preview.observation.member_count)))
                .push(text_input("Collection name",&draft.title).id("collection-browse-name").style(theme::TextInput::style()).on_input(|value|M::BrowseSaveTitleChanged(value).into()).on_submit(M::SubmitBrowseSave.into()))
                .push(row![close,save].spacing(12));
        }
        P::Submitting {..} => content=content.push(text("Saving… You can close this window; the result will remain available.")).push(close),
        P::Unknown {..} => content=content.push(text("A previous Save has no confirmed result. Check it before saving again."))
            .push(row![close,keyboard_action(button("Check result").style(theme::Button::Primary.style()).on_press(M::CheckBrowseSaveResult.into()),M::CheckBrowseSaveResult.into(), state.domains.ui.state.size_provider.scale)].spacing(12)),
        P::Saved(receipt) => {
            content=content.push(text(if receipt.available {"Collection saved."} else {"Save confirmed. This collection is no longer available."}));
            if receipt.available {content=content.push(row![close,keyboard_action(button("View collection").style(theme::Button::Primary.style()).on_press(M::OpenBrowseSaved.into()),M::OpenBrowseSaved.into(), state.domains.ui.state.size_provider.scale)].spacing(12));} else {content=content.push(close);}
        }
        P::Failed(error) => content=content.push(text(error)).push(close),
    }
    Some(
        container(scrollable(content).height(iced::Length::Shrink))
            .id("collection-browse-modal-content")
            .padding(24)
            .width(460)
            .max_height((state.window_size.height - 48.0).max(160.0))
            .into(),
    )
}
/// Root routes only modal navigation keys here. Text/IME and focused action
/// activation stay with their native widget; Enter never activates two controls.
pub fn browse_save_key(
    state: &crate::state::State,
    key: &iced::keyboard::Key,
    modifiers: iced::keyboard::Modifiers,
    repeat: bool,
    composing: bool,
) -> Option<super::CollectionsMessage> {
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
        Key::Named(Named::Escape) => {
            Some(super::CollectionsMessage::CancelBrowseSave)
        }
        Key::Named(Named::Tab) => Some(
            super::CollectionsMessage::BrowseSaveFocusNext(modifiers.shift()),
        ),
        _ => None,
    }
}
