//! Each editor has its own instructions, submit action, and slice of history.
use super::{Focus, Message as Session, Route, message};
use crate::{
    common::{messages::DomainMessage, ui_utils::icon_text_with_size},
    domains::{
        search::SearchMessage,
        ui::{
            types::ViewState,
            views::components::{
                primitives::{
                    ControlRole, ControlState, ControlStyle, action_row,
                    icon_action, material_surface,
                },
                search_workspace,
            },
        },
    },
    infra::shader_widgets::material::{
        AtmosphereMaterial, AtmosphereSource, MaterialStyle,
    },
    state::State,
};
use iced::{
    Alignment, Color, Element, Length, Rectangle, Size,
    widget::{self, Space, column, container, responsive, row, scrollable},
};
use lucide_icons::Icon;
use std::sync::OnceLock;
const PAGE_SIZE: usize = 20;
fn text<'a>(value: impl widget::text::IntoFragment<'a>) -> widget::Text<'a> {
    widget::text(value).font(iced::Font::with_name("Inter"))
}
fn source() -> Option<AtmosphereSource> {
    static SOURCE: OnceLock<Option<AtmosphereSource>> = OnceLock::new();
    SOURCE
        .get_or_init(|| {
            AtmosphereSource::from_encoded(include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../design/assets/atmosphere-001/teal.png"
            )))
        })
        .clone()
}
fn full(state: &State) -> bool {
    matches!(
        state.domains.ui.state.view,
        ViewState::Search(Route::History)
    )
}
pub(crate) const IDEAS: [&str; 3] = [
    "Quiet mysteries set by the sea",
    "Fast, funny movies for a Friday night",
    "Short series about people starting over",
];
fn rows(state: &State) -> impl Iterator<Item = &super::history::Summary> {
    let s = &state.domains.ui.state.search_sessions;
    let (start, count) = if full(state) {
        (s.page * PAGE_SIZE, PAGE_SIZE)
    } else {
        (0, 5)
    };
    s.visible_rows().skip(start).take(count)
}
fn examples(state: &State) -> bool {
    !full(state)
        && state.domains.ui.state.search_sessions.workspace.builder()
        && state.domains.search.state.query.is_empty()
}
pub(super) fn focus_order(
    state: &State,
    controls: &[widget::Id],
) -> Vec<Focus> {
    let s = &state.domains.ui.state.search_sessions;
    if s.confirm_clear {
        return vec![Focus::Cancel, Focus::Confirm];
    }
    if let Some(rename) = &s.rename {
        let mut order = vec![Focus::RenameQuery, Focus::RenameCancel];
        if !rename.saving && !rename.draft.trim().is_empty() {
            order.push(Focus::RenameSave);
        }
        return order;
    }
    let mut items = if full(state) {
        vec![Focus::Back, Focus::New]
    } else {
        let mut v = vec![Focus::Query, Focus::Back];
        if !state.domains.search.state.query.trim().is_empty()
            && super::editor_submit(state).is_some()
        {
            v.push(if s.workspace.builder() {
                Focus::Discover
            } else {
                Focus::Lookup
            });
        }
        if s.workspace.builder() {
            v.extend(controls.iter().cloned().map(Focus::BuilderControl));
        }
        if examples(state) {
            v.extend((0..IDEAS.len()).map(Focus::Example));
        }
        v
    };
    if full(state) && s.can_clear() {
        items.push(Focus::Clear);
    }
    if s.history_problem().is_some() && !s.loading {
        items.push(Focus::Retry);
    }
    for entry in rows(state) {
        items.push(Focus::Open(entry.id));
        if full(state) {
            items.push(Focus::Rename(entry.id));
        }
        if !entry.pending() {
            items.push(Focus::Delete(entry.id));
        }
    }
    if full(state) {
        if s.page > 0 {
            items.push(Focus::Previous);
        }
        if (s.page + 1) * PAGE_SIZE < s.row_count() {
            items.push(Focus::Next);
        }
    } else if s.row_count() > 0 {
        items.push(Focus::History);
    }
    items
}
pub(super) fn activation(f: &Focus) -> Option<DomainMessage> {
    Some(match f {
        Focus::Query | Focus::RenameQuery | Focus::BuilderControl(_) => {
            return None;
        }
        Focus::New => message(Session::New),
        Focus::Example(index) => DomainMessage::Search(
            SearchMessage::UpdateQuery(IDEAS.get(*index)?.to_string()),
        ),
        Focus::Lookup => DomainMessage::Search(SearchMessage::ExecuteSearch),
        Focus::Discover => DomainMessage::Search(SearchMessage::Discover),
        Focus::Back => message(Session::Back),
        Focus::Open(id) => message(Session::Resume(*id)),
        Focus::Delete(id) => message(Session::Delete(*id)),
        Focus::Rename(id) => message(Session::Rename(*id)),
        Focus::RenameSave => message(Session::RenameSave),
        Focus::RenameCancel => message(Session::RenameCancel),
        Focus::Retry => message(Session::Retry),
        Focus::History => message(Session::History),
        Focus::Clear => message(Session::AskClear),
        Focus::Cancel => message(Session::CancelClear),
        Focus::Confirm => message(Session::Clear),
        Focus::Previous | Focus::Next => return None,
    })
}
fn control(state: &State, f: &Focus) -> ControlState {
    ControlState {
        focused: state.domains.ui.state.search_sessions.focused.as_ref()
            == Some(f),
        selected: false,
    }
}
fn icon<'a>(
    state: &State,
    f: Focus,
    glyph: Icon,
    label: &str,
    action: Option<DomainMessage>,
) -> Element<'a, DomainMessage> {
    icon_action(
        glyph,
        label,
        f.id(),
        action,
        control(state, &f),
        &state.domains.ui.state.size_provider,
    )
}
pub fn view(state: &State) -> Element<'_, DomainMessage> {
    if matches!(state.domains.ui.state.view,ViewState::Search(Route::Results(id)) if id==state.domains.ui.state.search_sessions.active)
        && !state.domains.ui.state.search_sessions.loading
    {
        return crate::domains::ui::views::components::search_dropdown::desktop_scope(state,search_workspace::view(state,false));
    }
    responsive(move |bounds| entry(state, bounds)).into()
}
fn entry(state: &State, bounds: Size) -> Element<'_, DomainMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let s = &state.domains.ui.state.search_sessions;
    let scene = Rectangle {
        x: 0.0,
        y: crate::domains::ui::views::header::actual_height(state),
        width: bounds.width,
        height: bounds.height,
    };
    let material = |style| AtmosphereMaterial {
        source: source(),
        scene,
        style,
    };
    let mut entries = column![].spacing(12.0 * scale);
    for entry in rows(state) {
        let open = Focus::Open(entry.id);
        let delete = Focus::Delete(entry.id);
        let date = chrono::DateTime::from_timestamp_millis(entry.timestamp())
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%b %-d · %-I:%M %p")
                    .to_string()
            })
            .unwrap_or_default();
        let card = action_row(
            entry.label().as_ref(),
            Some(format!(
                "{} · {date}",
                if entry.pending() {
                    "Check status"
                } else if entry.discover {
                    "Draft"
                } else {
                    "Search"
                }
            )),
            if entry.discover {
                Icon::Sparkles
            } else {
                Icon::Search
            },
            open.id(),
            activation(&open),
            Some({
                let mut actions = row![].spacing(4.0 * scale);
                if full(state) {
                    let rename = Focus::Rename(entry.id);
                    actions = actions.push(icon(
                        state,
                        rename.clone(),
                        Icon::Pencil,
                        "Rename on this device",
                        activation(&rename),
                    ));
                }
                if !entry.pending() {
                    actions = actions.push(icon(
                        state,
                        delete.clone(),
                        Icon::X,
                        &format!("Delete {} from history", entry.label()),
                        activation(&delete),
                    ));
                }
                actions.into()
            }),
            control(state, &open),
            sizes,
        );
        entries = entries.push(material_surface(
            card,
            material(MaterialStyle::history(scale)),
        ));
    }
    if !full(state) {
        entries = entries.push(material_surface(
            action_row(
                if s.workspace.builder() {
                    "All drafts"
                } else {
                    "All searches"
                },
                None,
                Icon::History,
                Focus::History.id(),
                activation(&Focus::History),
                None,
                control(state, &Focus::History),
                sizes,
            ),
            material(MaterialStyle::history(scale)),
        ));
    }
    let title = s.workspace.history_title(full(state));
    let mut heading =
        row![text(title).size(23.0 * scale)].align_y(Alignment::Center);
    if full(state) {
        heading = heading.push(Space::new().width(Length::Fill)).push(icon(
            state,
            Focus::Clear,
            Icon::Trash2,
            "Clear history",
            s.can_clear().then(|| message(Session::AskClear)),
        ));
    }
    let mut copy = column![].spacing(12.0 * scale);
    if s.loading {
        copy = copy.push(text(s.history_loading_label()).size(16.0 * scale));
    }
    if let Some(error) = s.history_problem() {
        copy = copy.push(material_surface(
            action_row(
                if s.restore_failure.is_some() {
                    "Try opening again"
                } else {
                    "Retry history storage"
                },
                Some(error.to_owned()),
                Icon::RotateCcw,
                Focus::Retry.id(),
                (!s.loading).then(|| message(Session::Retry)),
                None,
                control(state, &Focus::Retry),
                sizes,
            ),
            material(MaterialStyle::history(scale)),
        ));
    }
    if !full(state) {
        copy = copy.push(text(if s.workspace.builder() {
            "Build a collection"
        } else {
            "Search your library"
        }).size(30.0 * scale))
        .push(text(if s.workspace.builder() {
            "Describe what belongs together. Review the picks from your library, refine the list and save when you’re ready."
        } else {
            "Enter a title or a person’s name. Choose Series in the results to find episodes."
        }).size(16.0 * scale));
        if s.workspace.builder() {
            let e = &state.domains.ui.state.exploration;
            copy = copy.push(
                text("Uses your movies and series. Watch history is excluded.")
                    .size(14.0 * scale)
                    .color(Color::from_rgb8(179, 192, 194)),
            );
            if let Some(options) =
                crate::domains::ui::exploration::view::controls(state, scale)
            {
                copy = copy.push(options);
            }
            if (e.blocked || e.quarantined.is_some() || e.error.is_some())
                && let Some(status) =
                    crate::domains::ui::exploration::view::status(state, scale)
            {
                copy = copy.push(status);
            }
        }
        if examples(state) {
            copy = copy
                .push(Space::new().height(4.0 * scale))
                .push(text("Try an idea").size(20.0 * scale));
            for (index, idea) in IDEAS.into_iter().enumerate() {
                let focus = Focus::Example(index);
                copy = copy.push(material_surface(
                    container(
                        widget::button(
                            row![
                                text(idea)
                                    .size(16.0 * scale)
                                    .width(Length::Fill),
                                icon_text_with_size(
                                    Icon::ArrowUpLeft,
                                    20.0 * scale
                                )
                            ]
                            .align_y(Alignment::Center)
                            .spacing(12.0 * scale),
                        )
                        .padding([14.0 * scale, 18.0 * scale])
                        .width(Length::Fill)
                        .on_press_maybe(activation(&focus))
                        .style(
                            ControlStyle::desktop(sizes).button(
                                ControlRole::Quiet,
                                control(state, &focus),
                            ),
                        ),
                    )
                    .id(focus.id())
                    .width(Length::Fill),
                    material(MaterialStyle::history(scale)),
                ));
            }
        }
        copy = copy.push(Space::new().height(8.0 * scale));
    }
    if full(state) || s.row_count() > 0 {
        copy = copy.push(heading);
    }
    if full(state) && s.row_count() == 0 && !s.loading {
        copy = copy.push(text(s.workspace.empty()).size(16.0 * scale));
    }
    if full(state) || s.row_count() > 0 {
        copy = copy.push(entries);
    }
    if full(state) {
        let pages = s.row_count().div_ceil(PAGE_SIZE).max(1);
        copy = copy.push(
            row![
                icon(
                    state,
                    Focus::Previous,
                    Icon::ChevronLeft,
                    "Previous page",
                    (s.page > 0).then(|| message(Session::Page(
                        s.page.saturating_sub(1)
                    )))
                ),
                text(format!("{} / {pages}", s.page + 1)).size(14.0 * scale),
                icon(
                    state,
                    Focus::Next,
                    Icon::ChevronRight,
                    "Next page",
                    (s.page + 1 < pages)
                        .then(|| message(Session::Page(s.page + 1)))
                )
            ]
            .align_y(Alignment::Center),
        );
    }
    let body = scrollable(
        container(container(copy).width(Length::Fill).max_width(620.0 * scale))
            .padding(
                iced::Padding::ZERO
                    .top(if bounds.width < 680.0 * scale {
                        24.0 * scale
                    } else {
                        (bounds.height * 0.075).min(64.0 * scale)
                    })
                    .bottom(24.0 * scale)
                    .left(24.0 * scale)
                    .right(24.0 * scale),
            )
            .center_x(Length::Fill),
    )
    .height(Length::Fill)
    .id("history-scroll");
    let toolbar: Element<'_, DomainMessage> = if full(state) {
        container(
            row![
                icon(
                    state,
                    Focus::Back,
                    Icon::ArrowLeft,
                    "Back",
                    activation(&Focus::Back)
                ),
                container(
                    widget::button(
                        text(s.workspace.new_label()).size(16.0 * scale)
                    )
                    .on_press(message(Session::New))
                    .style(
                        ControlStyle::desktop(sizes).button(
                            ControlRole::Quiet,
                            control(state, &Focus::New)
                        )
                    )
                )
                .id(Focus::New.id())
            ]
            .align_y(Alignment::Center),
        )
        .padding([12.0 * scale, 24.0 * scale])
        .width(Length::Fill)
        .into()
    } else {
        let available = !state.domains.search.state.query.trim().is_empty()
            && super::editor_submit(state).is_some();
        search_workspace::query_strip(
            state,
            bounds.width,
            icon(
                state,
                Focus::Back,
                Icon::ArrowLeft,
                "Back",
                activation(&Focus::Back),
            ),
            {
                let (focus, label) = if s.workspace.builder() {
                    (Focus::Discover, "Build draft")
                } else {
                    (Focus::Lookup, "Search")
                };
                container(
                    widget::button(text(label).size(16.0 * scale))
                        .padding([10.0 * scale, 16.0 * scale])
                        .on_press_maybe(available.then(|| {
                            DomainMessage::Search(s.workspace.submit())
                        }))
                        .style(ControlStyle::desktop(sizes).button(
                            ControlRole::Primary,
                            control(state, &focus),
                        )),
                )
                .id(focus.id())
                .into()
            },
        )
    };
    let content = column![
        material_surface(toolbar, material(MaterialStyle::search(scale))),
        body
    ]
    .height(Length::Fill);
    // The authenticated primary desktop route shares the root's selected B.
    // Keep the existing atmosphere on other presentations.
    let content: Element<'_, DomainMessage> =
        if !state.interface_mode.is_tenfoot()
            && state.domains.search.state.presentation
                == crate::domains::search::types::SearchPresentation::Page
        {
            content.into()
        } else {
            material_surface(content, material(MaterialStyle::atmosphere()))
        };
    let modal: Option<Element<'_, DomainMessage>> = if let Some(rename) =
        &s.rename
    {
        let input = widget::text_input(
            if s.workspace.builder() {
                "Draft name"
            } else {
                "Search name"
            },
            &rename.draft,
        )
        .id("history-rename-input")
        .font(iced::Font::with_name("Inter"))
        .size(18.0 * scale)
        .padding(12.0 * scale)
        .on_input(|value| message(Session::RenameDraft(value)))
        .on_submit(message(Session::RenameSave));
        let input = crate::common::editable_input::editable(
            input,
            &rename.draft,
            widget::Id::from("history-rename-input"),
        );
        let mut panel =
            column![text("Name on this device").size(23.0 * scale), input,]
                .spacing(16.0 * scale);
        if let Some(error) = &s.error {
            panel = panel.push(
                text(error)
                    .size(14.0 * scale)
                    .color(Color::from_rgb8(225, 166, 144)),
            );
        }
        panel = panel.push(
            row![
                icon(
                    state,
                    Focus::RenameCancel,
                    Icon::X,
                    "Cancel rename",
                    Some(message(Session::RenameCancel))
                ),
                Space::new().width(Length::Fill),
                icon(
                    state,
                    Focus::RenameSave,
                    Icon::Check,
                    if rename.saving {
                        "Saving…"
                    } else {
                        "Save name"
                    },
                    (!rename.saving && !rename.draft.trim().is_empty())
                        .then(|| message(Session::RenameSave))
                ),
            ]
            .align_y(Alignment::Center),
        );
        let dialog = container(scrollable(panel).height(Length::Shrink))
            .padding(24.0 * scale)
            .width(Length::Fill)
            .max_width(560.0 * scale)
            .max_height((bounds.height - 32.0 * scale).max(1.0))
            .style(|_| container::Style {
                background: Some(Color::from_rgb8(17, 27, 35).into()),
                border: iced::Border {
                    color: Color::from_rgb8(56, 80, 90),
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            });
        Some(
            widget::mouse_area(
                container(dialog)
                    .padding(16.0 * scale)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(Color::BLACK.scale_alpha(0.6).into()),
                        ..Default::default()
                    }),
            )
            .on_press(message(Session::RenameCancel))
            .into(),
        )
    } else if s.confirm_clear {
        use crate::domains::ui::views::components::primitives::{
            ConfirmationAction, confirmation_panel,
        };
        let dialog = confirmation_panel(
            s.workspace.confirmation(),
            s.workspace.clear_detail(),
            ConfirmationAction {
                id: Focus::Cancel.id(),
                label: "Cancel".into(),
                message: message(Session::CancelClear),
                focused: control(state, &Focus::Cancel).focused,
            },
            ConfirmationAction {
                id: Focus::Confirm.id(),
                label: "Clear history".into(),
                message: message(Session::Clear),
                focused: control(state, &Focus::Confirm).focused,
            },
            sizes,
        );
        Some(
            widget::mouse_area(
                container(dialog)
                    .padding(24.0 * scale)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .style(|_| container::Style {
                        background: Some(Color::BLACK.scale_alpha(0.6).into()),
                        ..Default::default()
                    }),
            )
            .on_press(message(Session::CancelClear))
            .into(),
        )
    } else {
        None
    };
    // Keep the history tree and scroll anchor, but suppress its input and
    // tooltip overlays for the lifetime of either dialog.
    let content =
        crate::domains::ui::widgets::modal_scope::optional_modal_scope(
            content,
            modal,
            |_, _, _, _| None,
        );
    super::input::scope(content, state)
}
