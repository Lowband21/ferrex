use super::{
    Message, PersonalState,
    model::*,
    visual::{self, Context},
};
use ferrex_player_kit::Icon;
use iced::{
    Element, Length,
    widget::{column, container, responsive, row, scrollable, text_input},
};

pub(super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    responsive(move |bounds| picker(state, c.measured(bounds))).into()
}

fn picker<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let p = c.palette;
    let Some(draft) = &state.draft else {
        return c.label("Open a channel to add sources.", 18.0).into();
    };
    let tab = state.presentation.picker_tab;
    let query = match tab {
        PickerTab::Series => &state.presentation.series_query,
        PickerTab::Collections => &state.presentation.collections_query,
    };
    let page = state.picker_page();
    let target = ReadTarget::Picker(draft.id, tab);
    let busy = state.reads.in_flight(&target);
    let following = super::standard::following_entry(state);
    let mut results = column![].spacing(c.scale(8.0));
    for item in &page.items {
        let added = draft
            .sources
            .iter()
            .any(|source| source.target == item.target);
        let mut labels = column![c.label(&item.title, 18.0)]
            .spacing(4)
            .width(Length::Fill);
        if let Some(subtitle) = &item.subtitle {
            labels = labels.push(c.muted(subtitle, 12.0));
        }
        let mut result = row![labels]
            .spacing(c.scale(16.0))
            .align_y(iced::Alignment::Center);
        if let Some(media) = item.target.media_id() {
            result = row![
                c.artwork(media, format!("personal-picker:{media:?}"), 64.0),
                result
            ]
            .spacing(c.scale(16.0));
        }
        let offer = super::standard::SeriesChoice::for_row(state, item);
        let can_choose = !following || offer.is_some();
        let choose = offer
            .as_ref()
            .is_some_and(|choice| choice.channel.is_some());
        let event = offer
            .map(Message::ChooseFollowing)
            .unwrap_or_else(|| Message::Choose(item.clone()));
        let enabled = !added
            && super::standard::seed_supported(state)
            && can_choose
            && draft.sources.len()
                < state.limits.as_ref().map_or(0, |l| l.max_sources);
        let add = if following || c.root.interface_mode.is_tenfoot() {
            let word = match (following, choose, added) {
                (true, true, _) => "Open Following",
                (true, false, _) => "Follow",
                (_, _, true) => "Added",
                _ => "Add source",
            };
            c.action(word, event, enabled, !added)
        } else if added {
            c.tool("Already added", Icon::Check, event, false)
        } else {
            c.tool("Add source", Icon::Plus, event, enabled)
        };
        result = result.push(add);
        results = results.push(
            container(result)
                .padding(c.scale(12.0))
                .style(move |_| p.panel(p.panel)),
        );
    }
    if following {
        if let Some(error) = &state.following.error {
            results =
                results.push(c.muted(error.clone(), 15.0)).push(c.helper(
                    Icon::RefreshCw,
                    "Check Follow status",
                    Message::RefreshFollowing,
                    true,
                ));
        }
        if let Some((_, command, _)) = state.preset_follow {
            if let Some(attempt) = state.writes.get(&command) {
                if attempt.unresolved() {
                    results = results
                        .push(c.muted("Following isn’t confirmed yet.", 15.0));
                    if attempt.phase != WritePhase::Pending {
                        results = results.push(c.action(
                            "Retry original Follow",
                            Message::RetryWrite(command),
                            true,
                            true,
                        ));
                    }
                } else if let Some(error) = &attempt.failure {
                    results = results.push(c.muted(error.to_string(), 15.0));
                }
            }
        }
        results = results.push(visual::errors(state, c));
    }
    if let Some(error) = &page.error {
        results = results.push(
            row![
                c.label(error, 15.0),
                c.helper(
                    Icon::RefreshCw,
                    "Retry",
                    Message::PickerSearch,
                    !busy
                )
            ]
            .align_y(iced::Alignment::Center)
            .spacing(12),
        );
    } else if busy {
        results = results.push(c.muted(
            if tab == PickerTab::Collections && !query.trim().is_empty() {
                "Searching saved collections…"
            } else {
                "Loading sources…"
            },
            15.0,
        ));
    } else if page.loaded && page.items.is_empty() {
        results = results.push(c.muted(
            match tab {
                PickerTab::Series => "No series found. Try another title.",
                PickerTab::Collections if page.cursor.is_some() => "No matches in the collections searched so far. More collections remain.",
                PickerTab::Collections if !query.trim().is_empty() => "No saved collections match this title.",
                PickerTab::Collections => "No saved collections found.",
            },
            15.0,
        ));
    }
    if page.cursor.is_some() {
        results = results.push(c.helper(
            Icon::ArrowDown,
            if tab == PickerTab::Collections && !query.trim().is_empty() {
                "Search more collections"
            } else {
                "Show more"
            },
            Message::PickerMore,
            !busy,
        ));
    }
    let search = super::entry::field(
        state,
        c,
        super::entry::Field::Search(tab),
        text_input(
            if tab == PickerTab::Series {
                "Search series"
            } else {
                "Search saved collections"
            },
            query,
        )
        .style(crate::domains::ui::theme::TextInput::style())
        .id(iced::widget::Id::from(format!(
            "personal-picker:{:?}:{tab:?}",
            draft.id
        )))
        .on_input(Message::PickerQuery)
        .on_submit(Message::PickerSearch)
        .padding(c.scale(12.0))
        .size(c.scale(15.0)),
    );
    let search = if c.root.interface_mode.is_tenfoot() {
        search
    } else {
        row![
            search,
            c.tool("Search", Icon::Search, Message::PickerSearch, !busy)
        ]
        .spacing(c.scale(8.))
        .align_y(iced::Alignment::Center)
        .into()
    };
    container(
        scrollable(
            column![
                visual::header(
                    c,
                    if following {
                        "Choose a series to follow"
                    } else {
                        "Add sources"
                    },
                    true
                ),
                if following {
                    Element::from(c.muted("Following keeps new episodes together and uses your regular watch progress.",15.))
                } else {Element::from(row![
                    c.choice(
                        "Series",
                        tab == PickerTab::Series,
                        Message::PickerTab(PickerTab::Series),
                        true
                    ),
                    c.choice(
                        "Collections",
                        tab == PickerTab::Collections,
                        Message::PickerTab(PickerTab::Collections),
                        true
                    ),
                ]
                .spacing(c.scale(8.0)))},
                search,
                results,
                c.action(
                    if following && super::standard::pending_follow(state) {"Back to guide"} else if following { "Cancel" } else { "Done" },
                    if following && super::standard::pending_follow(state) {Message::Back} else if following {
                        Message::CancelEditing
                    } else {
                        Message::PickerDone
                    },
                    true,
                    true
                ),
            ]
            .spacing(c.scale(if c.short() { 10.0 } else { 18.0 })),
        )
        .id(iced::widget::Id::from(format!(
            "personal-picker-list:{:?}:{tab:?}",
            draft.id
        )))
        .on_scroll(|v| Message::PickerScrolled(v.absolute_offset().y))
        .height(Length::Fill),
    )
    .padding(c.inset())
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}
