//! Approved J composition; state, recovery and catalog access stay in the controller.
use super::{Focus, Message as Session, Route, message};
use crate::{
    common::messages::DomainMessage,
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
fn rows(state: &State) -> &[super::history::Summary] {
    let s = &state.domains.ui.state.search_sessions;
    if full(state) {
        let start = (s.page * PAGE_SIZE).min(s.rows.len());
        &s.rows[start..(start + PAGE_SIZE).min(s.rows.len())]
    } else {
        &s.rows[..s.rows.len().min(5)]
    }
}
pub(super) fn focus_order(state: &State) -> Vec<Focus> {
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
        if !state.domains.search.state.query.trim().is_empty() {
            v.extend([Focus::Lookup, Focus::Discover]);
        }
        v
    };
    if full(state) && !s.rows.is_empty() {
        items.push(Focus::Clear);
    }
    if s.error.is_some() && !s.loading {
        items.push(Focus::Retry);
    }
    for entry in rows(state) {
        items.push(Focus::Open(entry.id));
        if full(state) {
            items.push(Focus::Rename(entry.id));
        }
        items.push(Focus::Delete(entry.id));
    }
    if full(state) {
        if s.page > 0 {
            items.push(Focus::Previous);
        }
        if (s.page + 1) * PAGE_SIZE < s.rows.len() {
            items.push(Focus::Next);
        }
    } else {
        items.push(Focus::History);
    }
    items
}
pub(super) fn activation(f: &Focus) -> Option<DomainMessage> {
    Some(match f {
        Focus::Query | Focus::RenameQuery => return None,
        Focus::New => message(Session::Fresh),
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
        y: state.domains.ui.state.view.header_height().unwrap_or(0.0) * scale,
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
                if entry.discover { "Discover" } else { "Search" }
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
                actions
                    .push(icon(
                        state,
                        delete.clone(),
                        Icon::X,
                        &format!("Delete {} from history", entry.label()),
                        activation(&delete),
                    ))
                    .into()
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
                "View history",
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
    let title = if full(state) {
        "Exploration history"
    } else {
        "Recent explorations"
    };
    let mut heading =
        row![text(title).size(23.0 * scale)].align_y(Alignment::Center);
    if full(state) {
        heading = heading.push(Space::new().width(Length::Fill)).push(icon(
            state,
            Focus::Clear,
            Icon::Trash2,
            "Clear history",
            (!s.rows.is_empty()).then(|| message(Session::AskClear)),
        ));
    }
    let mut copy =
        column![heading, Space::new().height(24.0 * scale)].spacing(0);
    if s.loading {
        copy = copy.push(text("Loading history…").size(16.0 * scale));
    }
    if let Some(error) = &s.error {
        copy = copy
            .push(
                text(error)
                    .size(14.0 * scale)
                    .color(Color::from_rgb8(225, 166, 144)),
            )
            .push(icon(
                state,
                Focus::Retry,
                Icon::RotateCcw,
                "Retry history storage",
                (!s.loading).then(|| message(Session::Retry)),
            ));
    }
    if full(state) && s.rows.is_empty() && !s.loading {
        copy = copy
            .push(text("No explorations in history yet.").size(16.0 * scale));
    }
    copy = copy.push(entries);
    if full(state) {
        let pages = s.rows.len().div_ceil(PAGE_SIZE).max(1);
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
                    .top((bounds.height * 0.1).min(72.0 * scale))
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
                    widget::button(text("New search").size(16.0 * scale))
                        .on_press(message(Session::Fresh))
                        .style(ControlStyle::new(sizes).button(
                            ControlRole::Quiet,
                            control(state, &Focus::New)
                        ))
                )
                .id(Focus::New.id())
            ]
            .align_y(Alignment::Center),
        )
        .padding([12.0 * scale, 24.0 * scale])
        .width(Length::Fill)
        .into()
    } else {
        let available = !state.domains.search.state.query.trim().is_empty();
        search_workspace::query_strip(
            state,
            icon(
                state,
                Focus::Back,
                Icon::ArrowLeft,
                "Back",
                activation(&Focus::Back),
            ),
            row![
                icon(
                    state,
                    Focus::Lookup,
                    Icon::Search,
                    "Search · Enter",
                    available.then(|| DomainMessage::Search(
                        SearchMessage::ExecuteSearch
                    ))
                ),
                icon(
                    state,
                    Focus::Discover,
                    Icon::Sparkles,
                    "Discover · Ctrl+Enter",
                    available.then(|| DomainMessage::Search(
                        SearchMessage::Discover
                    ))
                ),
            ]
            .spacing(12.0 * scale)
            .align_y(Alignment::Center)
            .into(),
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
        let input = widget::text_input("Exploration name", &rename.draft)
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
                background: Some(Color::from_rgb8(38, 40, 51).into()),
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
            "Clear exploration history?",
            "Remove all entries from history on this device? Saved collections will remain.",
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
