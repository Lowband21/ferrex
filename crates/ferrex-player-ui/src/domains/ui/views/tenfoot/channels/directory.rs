use super::{EditorTarget, controls};
use crate::domains::ui::artwork::{self, Entity, Variant};
use crate::{
    common::messages::DomainMessage,
    domains::ui::channels::authoring::personal::{
        Message, PersonalState, PresentationContext,
        model::{ReadTarget, Route},
    },
};
use iced::{
    Alignment, Element, Length,
    widget::{column, container, responsive, row, scrollable},
};

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
) -> Element<'a, DomainMessage> {
    responsive(move |bounds| contents(state, c, editor, bounds.width)).into()
}

fn contents<'a>(
    state: &'a PersonalState,
    c: PresentationContext<'a>,
    editor: impl Fn(EditorTarget) -> Option<DomainMessage> + Copy + 'a,
    viewport_width: f32,
) -> Element<'a, DomainMessage> {
    let narrow = viewport_width < c.scale(720.0);
    let mut content = column![row![
        c.label("Channels", 40.0),
        controls::domain_action(c, crate::domains::ui::channels::authoring::personal::focus_id(&crate::domains::ui::channels::authoring::personal::model::FocusKey::NewChannel), "New channel in Desktop mode", editor(EditorTarget::NewPersonalChannel), false),
        controls::action(c, "Refresh", Message::Load, true, false),
    ].spacing(c.scale(24.0)).align_y(Alignment::Center).wrap()]
        .spacing(c.scale(24.0));
    if state.draft.is_some() {
        content = content.push(controls::domain_action(
            c,
            iced::widget::Id::from("tenfoot-channels-retained-draft"),
            "Continue channel draft in Desktop mode",
            editor(EditorTarget::RetainedChannelDraft),
            false,
        ));
    }
    if let Some(reason) =
        crate::domains::ui::shell_ui::tenfoot::editor_blocked_reason(
            c.root,
            EditorTarget::NewPersonalChannel,
        )
    {
        content = content.push(c.muted(reason, 24.0));
    }
    if !state.capability_checked
        || state.reads.in_flight(&ReadTarget::Directory)
    {
        content = content.push(c.muted("Loading channels…", 26.0));
    } else if state.limits.is_none() {
        content = content.push(
            c.muted("Personal channels unavailable on this server", 26.0),
        );
    }
    let channels: Vec<_> = state
        .channels
        .iter()
        .filter(|channel| !channel.archived)
        .collect();
    if channels.is_empty()
        && state.capability_checked
        && !state.reads.in_flight(&ReadTarget::Directory)
        && state.error.is_none()
        && state.limits.is_some()
    {
        content = content.push(c.muted("No channels yet", 26.0));
    }
    for channel in channels {
        let selected = matches!(state.presentation.route, Route::Board(id) if id == channel.id);
        let mut card = column![controls::action(
            c,
            &channel.title,
            Message::Open(channel.id),
            !channel.personal || state.limits.is_some(),
            selected
        )]
        .spacing(c.scale(10.0));
        if let Some(board) = state.boards.get(&channel.id) {
            if let Some(turn) = &board.current {
                if let Some(item) = turn.items.get(board.item_index) {
                    card = card.push(c.label(&item.title, 28.0));
                    if let Some(subtitle) = c.item_subtitle(item) {
                        card = card.push(c.muted(subtitle, 24.0));
                    }
                    card = card.push(c.muted(
                        if board.has_started {
                            "Saved place"
                        } else {
                            "Ready to play"
                        },
                        22.0,
                    ));
                }
            } else if board.sources.is_empty() {
                card = card.push(c.muted("No sources · Channel kept", 22.0));
            }
        }
        let poster = artwork::entity_image(
            c.root,
            Entity::Channel(channel.id),
            Variant::Poster,
            None,
            c.scale(80.0),
            c.scale(120.0),
        )
        .map(DomainMessage::Ui);
        let card = card.width(Length::Fill);
        // Preserve the action's full native text width at large UI scales.
        // Its stable focus ID and read-only channel opener remain unchanged.
        let body: Element<'a, DomainMessage> = if narrow {
            column![poster, card].spacing(c.scale(22.0)).into()
        } else {
            row![poster, card]
                .spacing(c.scale(22.0))
                .align_y(Alignment::Center)
                .into()
        };
        content = content.push(
            container(body)
                .padding(c.scale(22.0))
                .width(Length::Fill)
                .style(move |_| c.palette.panel(c.palette.panel)),
        );
    }
    content = content.push(controls::errors(state, c));
    // Keep decorative vertical gutters in the scroll content so large UI
    // scales retain the full viewport for the selected native action.
    let content = container(content)
        .padding([c.scale(32.0), c.scale(if narrow { 16.0 } else { 32.0 })]);
    container(scrollable(content).id("tenfoot-channels-directory"))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.background))
        .into()
}
