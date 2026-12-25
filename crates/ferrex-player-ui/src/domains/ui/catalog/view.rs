//! Desktop controls for a single checked visit. Only in-memory cover handles
//! enter Iced and no item fields are written to the shell's saved routes.
use super::*;
use crate::domains::ui::theme::{Button, Container, MediaServerTheme};
use iced::{
    Alignment, ContentFit, Element, Length,
    widget::{
        Space, button, column, container, row, scrollable, text, text_input,
    },
};

use crate::common::focus::FocusRect;
use crate::domains::ui::{
    views::{
        library,
        library_surface::{self, SurfaceGeometry},
        tenfoot::{
            self,
            components::{self, navigation as nav},
        },
    },
    widgets::keyboard_action::keyboard_action_with_id,
};

fn kind(code: &str) -> &str {
    match code {
        "film.movie" => "Movie",
        "tv.series" => "Series",
        "tv.season" => "Season",
        "tv.episode" => "Episode",
        "personal.video" => "Personal video",
        "creator.upload" => "Upload",
        "music.recording" => "Recording",
        "music.release" => "Release",
        "audio.book" => "Audiobook",
        "podcast.episode" => "Podcast episode",
        "book.volume" => "Book",
        "comic.volume" => "Comic",
        "photo.image" => "Photo",
        _ => "Video",
    }
}
fn caption<'a>(value: impl Into<String>) -> iced::widget::Text<'a> {
    text(value.into())
        .size(15)
        .color(MediaServerTheme::TEXT_SECONDARY)
}

fn action_button<'a>(
    control: iced::widget::Button<'a, UiMessage>,
    action: Option<UiMessage>,
) -> Element<'a, UiMessage> {
    let Some(message) = action else {
        return control.into();
    };
    crate::domains::ui::widgets::keyboard_action::keyboard_action(
        control.on_press(message.clone()),
        message,
        1.0,
    )
}

impl Surface {
    fn control(
        &self,
        label: &'static str,
        action: Action,
        enabled: bool,
        style: Button,
    ) -> Element<'static, UiMessage> {
        let active = enabled && (!self.busy || matches!(action, Action::Back));
        action_button(
            button(text(label).size(16))
                .padding([10, 16])
                .style(style.style()),
            active.then(|| {
                UiMessage::Catalog(Message::Click(self.token(), action))
            }),
        )
    }

    fn click(&self, action: Action) -> UiMessage {
        UiMessage::Catalog(Message::Click(self.token(), action))
    }

    fn pager(&self) -> Element<'static, UiMessage> {
        if self.previous.len() <= 1 && self.next.is_none() {
            return Space::new().into();
        }
        row![
            self.control(
                "Previous",
                Action::Previous,
                self.previous.len() > 1,
                Button::Secondary
            ),
            self.control(
                "Next",
                Action::Next,
                self.next.is_some(),
                Button::Secondary
            ),
        ]
        .spacing(12)
        .into()
    }

    fn art_view(
        &self,
        title: &CatalogTitle,
        width: f32,
        height: f32,
    ) -> Element<'static, UiMessage> {
        if let Some(handle) = title
            .cover_path
            .as_ref()
            .and_then(|path| self.covers.get(path))
        {
            image(handle.clone())
                .width(width)
                .height(height)
                .content_fit(ContentFit::Contain)
                .into()
        } else {
            container(crate::common::ui_utils::icon_text_with_size(
                lucide_icons::Icon::Video,
                32.,
            ))
            .center_x(width)
            .center_y(height)
            .style(Container::Card.style())
            .into()
        }
    }
}

/// This replaces the indexed source fields in the normal Create Library form.
/// The form continues to own the name, type, save and cancel actions.
pub(crate) fn folders(state: &State) -> Element<'_, UiMessage> {
    let Some(s) = active(state).filter(|_| can_create(state)) else {
        return Space::new().into();
    };
    let secondary =
        |label, action| s.control(label, action, true, Button::Secondary);
    let mut body = column![caption("Only you can see this library until you grant access. Ferrex reads the original files in place.")].spacing(12);
    if let Some(message) = &s.notice {
        body = body.push(text(message));
    }
    if s.roots.is_empty() {
        body = body.push(caption("Choose one or more folders on the server."))
    }
    for root in &s.roots {
        body = body.push(
            row![
                text(root),
                Space::new().width(Length::Fill),
                secondary("Remove", Action::Choose(root.clone()))
            ]
            .align_y(Alignment::Center),
        );
    }

    body = body.push(text(format!("Server folders /{}", s.parent)).size(20));
    if !s.parent.is_empty() {
        body = body.push(secondary(
            "Up one folder",
            Action::Parent(
                s.parent.rsplit_once('/').map_or("", |p| p.0).into(),
            ),
        ));
    }
    for source in &s.sources {
        let path = s.path(&source.name);
        let picked = s.roots.contains(&path);
        let select = s.control(
            if picked {
                "Selected"
            } else if !source.selectable {
                "In use"
            } else {
                "Add folder"
            },
            Action::Choose(path.clone()),
            source.selectable && !picked,
            Button::Secondary,
        );
        body = body.push(
            row![
                text(&source.name),
                Space::new().width(Length::Fill),
                secondary("Open", Action::Parent(path)),
                select
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        );
    }
    if s.sources.is_empty() && !s.busy {
        body = body.push(caption("No more folders available here."))
    }

    if s.busy {
        body = body.push(caption("Working…"));
    }
    body.push(s.pager()).into()
}

pub(crate) fn management_rows(
    state: &State,
    blocked: bool,
) -> Vec<Element<'_, UiMessage>> {
    let Some(s) = active(state).filter(|_| admin(state)) else {
        return Vec::new();
    };
    libraries(state)
        .filter(|(_, folder)| s.controls.owned.contains(&folder.id))
        .map(|(_, folder)| management_card(state, s, folder, blocked))
        .collect()
}

fn management_card<'a>(
    state: &'a State,
    s: &'a Surface,
    folder: &'a CatalogFolder,
    blocked: bool,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let selected =
        s.managing && s.selected().is_some_and(|row| row.id == folder.id);
    let sharing =
        selected && matches!(s.nav.visit().route, CatalogRoute::Sharing { .. });
    let mut actions = row![].spacing(sizes.scale(10.0));
    if sharing {
        actions = actions.push(s.control(
            "Done",
            Action::Back,
            true,
            Button::Secondary,
        ));
    } else {
        if s.controls.scan && state.permission_checker().can_scan_libraries() {
            actions = actions.push(s.control(
                "Start scan",
                Action::Scan(folder.id.clone()),
                !blocked,
                Button::Secondary,
            ));
        }
        actions = actions.push(s.control(
            "Manage access",
            Action::People(folder.id.clone()),
            !blocked,
            Button::Secondary,
        ));
    }
    let heading = column![
        text(&folder.name)
            .size(sizes.font.body_lg)
            .color(MediaServerTheme::TEXT_PRIMARY),
        text("Personal Videos")
            .size(sizes.font.caption)
            .color(MediaServerTheme::TEXT_SECONDARY),
    ]
    .spacing(sizes.scale(5.0));
    let mut body = column![
        row![heading, Space::new().width(Length::Fill), actions.wrap()]
            .align_y(Alignment::Center)
            .wrap()
    ]
    .spacing(sizes.spacing.sm);
    if selected {
        if let Some(notice) = &s.notice {
            body = body.push(caption(notice));
        }
        if s.busy {
            body = body.push(caption("Working…"));
        }
    }
    if sharing {
        body = body.push(access_controls(s, blocked));
    }
    container(body)
        .width(Length::Fill)
        .padding(sizes.scale(15.0))
        .style(Container::Card.style())
        .into()
}

fn access_controls(s: &Surface, blocked: bool) -> Element<'_, UiMessage> {
    let token = s.token();
    let search = text_input("Username", &s.query)
        .style(crate::domains::ui::theme::TextInput::style())
        .on_input(move |value| {
            UiMessage::Catalog(Message::Click(token, Action::Username(value)))
        })
        .on_submit_maybe((!blocked && !s.busy).then(|| s.click(Action::Find)))
        .padding(10);
    let mut body = column![
        caption("Only invited accounts with library permission can see it. Search by exact username."),
        row![
            search,
            s.control("Find", Action::Find, !blocked, Button::Primary),
        ].spacing(12),
    ].spacing(12);
    for person in &s.people {
        let label = if !person.eligible {
            "Blocked by content permissions"
        } else if person.shared {
            "Has access"
        } else {
            "No access"
        };
        let action = s.control(
            if person.shared {
                "Revoke access"
            } else {
                "Grant access"
            },
            Action::Share(person.clone()),
            !blocked && (person.shared || person.eligible),
            if person.shared {
                Button::Destructive
            } else {
                Button::Primary
            },
        );
        let account =
            column![text(&person.username).size(19), caption(label)].spacing(4);
        body = body.push(
            row![account, Space::new().width(Length::Fill), action]
                .align_y(Alignment::Center),
        );
    }
    if s.people.is_empty() && !s.busy {
        body = body.push(caption("No matching accounts."));
    }
    body.push(s.pager()).into()
}

/// The existing library surface owns row geometry, scrollbars and card
/// windows. Private items have no film MediaID or reusable image key.
const GRID: &str = "library-personal-grid";
pub(super) fn fresh_grid() -> library_surface::SurfaceState {
    library_surface::SurfaceState {
        scroll_id: iced::widget::Id::new(GRID),
        ..Default::default()
    }
}

fn geometry(state: &State, mode: ViewMode) -> (SurfaceGeometry, f32) {
    let scale = state.domains.ui.state.size_provider.scale;
    if state.interface_mode.is_tenfoot() {
        let width = tenfoot::content_width(state);
        (
            tenfoot::browse::geometry(state, mode, width),
            tenfoot::browse::inset(state, width),
        )
    } else {
        let width = state.window_size.width;
        (
            library::geometry(state, mode, width),
            library_surface::view::content_inset(width, scale),
        )
    }
}

fn card_key(index: usize) -> crate::common::focus::SemanticFocusKey {
    nav::key("browse-video", index.to_string(), "details")
}

fn card<'a>(
    state: &'a State,
    s: &'a Surface,
    index: usize,
    title: &'a CatalogTitle,
    geo: SurfaceGeometry,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let scale = sizes.scale;
    let tv = state.interface_mode.is_tenfoot();
    let wide = s.mode == ViewMode::Wide;
    let key = card_key(index);
    let message = s.click(Action::Detail(title.target.item.clone()));
    let width = (geo.card_width - 8.0 * scale).max(1.0);
    let height = (geo.card_height - 8.0 * scale).max(1.0);
    let short = height < 135. * scale;
    let art_height = if wide {
        library_surface::view::wide_art_height(geo, scale)
    } else {
        (height - (if tv { 88.0 } else { 64.0 }) * scale).max(1.)
    };
    let title_size = if tv {
        22.0
    } else if wide {
        20.0
    } else {
        16.0
    };
    let metadata = if title.available {
        kind(&title.kind)
    } else {
        "Unavailable"
    };
    let mut content = column![].spacing(4.0 * scale).width(width);
    if !short {
        content = content.push(s.art_view(title, width, art_height));
    }
    content = content
        .push(
            container(
                components::label(&title.title, title_size * scale)
                    .width(Length::Fill),
            )
            .height(title_size * scale * if tv { 2.45 } else { 2.0 })
            .clip(true),
        )
        .push(
            components::label(
                metadata,
                if tv { 18.0 * scale } else { 14.0 * scale },
            )
            .color(components::MUTED),
        );
    if wide && !tv {
        let mut actions = row![].spacing(8. * scale);
        if title.available
            && title.kind == "personal.video"
            && playback::supported(state)
            && playback::can_start(state)
        {
            actions = actions.push(library_surface::view::wide_action(
                state,
                format!("browse-video-{index}-play"),
                "Play",
                true,
                s.click(Action::PlayTitle(title.target.item.clone())),
            ));
        }
        actions = actions.push(library_surface::view::wide_action(
            state,
            nav::widget_id(&key),
            "Details",
            false,
            message.clone(),
        ));
        let art = button(content)
            .padding(0)
            .on_press(message)
            .style(Button::Text.style());
        return container(column![art, actions.wrap()].spacing(16. * scale))
            .width(width)
            .style(Container::Card.style())
            .into();
    }
    let primary =
        button(container(content).width(width).height(height).clip(true))
            .padding(0)
            .on_press(message.clone())
            .style(Button::Text.style());
    let result =
        keyboard_action_with_id(primary, message, scale, nav::widget_id(&key));
    if tv {
        components::frame(result, nav::focused(state, &key), scale)
    } else {
        container(result).padding(4.0 * scale).into()
    }
}

struct Control {
    id: &'static str,
    label: &'static str,
    action: Action,
    primary: bool,
    enabled: bool,
}
impl Control {
    fn new(id: &'static str, label: &'static str, action: Action) -> Self {
        Self {
            id,
            label,
            action,
            primary: false,
            enabled: true,
        }
    }
    fn primary(mut self, enabled: bool) -> Self {
        self.primary = true;
        self.enabled = enabled;
        self
    }
    fn key(&self) -> crate::common::focus::SemanticFocusKey {
        nav::key("browse-video-actions", self.id, "activate")
    }
    fn enabled(&self, s: &Surface) -> bool {
        self.enabled && (!s.busy || matches!(self.action, Action::Back))
    }
    fn view(self, state: &State, s: &Surface) -> Element<'static, UiMessage> {
        let scale = state.domains.ui.state.size_provider.scale;
        let key = self.key();
        let enabled = self.enabled(s);
        let message = s.click(self.action);
        let id = nav::widget_id(&key);
        if enabled && state.interface_mode.is_tenfoot() {
            return components::action(
                self.label,
                id,
                message,
                self.primary,
                nav::focused(state, &key),
                scale,
            );
        }
        let button = button(text(self.label).size(16.0 * scale))
            .padding([10.0 * scale, 16.0 * scale])
            .style(
                if self.primary {
                    Button::Primary
                } else {
                    Button::Secondary
                }
                .style(),
            );
        if enabled {
            keyboard_action_with_id(
                button.on_press(message.clone()),
                message,
                scale,
                id,
            )
        } else {
            button.into()
        }
    }
}

fn controls(state: &State, s: &Surface) -> Vec<Control> {
    let mut buttons = Vec::new();
    let details = matches!(s.nav.visit().route, CatalogRoute::Detail { .. });
    if details || matches!(s.nav.visit().route, CatalogRoute::Children { .. }) {
        buttons.push(Control::new("back", "Back", Action::Back));
    }
    if let Some(detail) = s.detail.as_ref() {
        let title = &detail.summary;
        let playable = playback::supported(state)
            && playback::can_start(state)
            && detail.choices.iter().any(|c| c.playable);
        match catalog_action(&title.kind, title.available, true, true) {
            CatalogAction::Video | CatalogAction::Audio => {
                buttons.push(
                    Control::new("play", "Play / resume", Action::Play(false))
                        .primary(playable),
                );
                buttons.push(Control {
                    enabled: playable,
                    ..Control::new("start", "From start", Action::Play(true))
                });
            }
            CatalogAction::Viewing | CatalogAction::Episodes => {
                if matches!(title.kind.as_str(), "tv.series" | "tv.season") {
                    let series = title.kind == "tv.series";
                    if detail.orderings.iter().any(|order| {
                        order == if series { "season" } else { "episode" }
                    }) {
                        buttons.push(Control::new(
                            "children",
                            if series {
                                "Browse seasons"
                            } else {
                                "Browse episodes"
                            },
                            Action::Children,
                        ));
                    }
                }
                if viewing::ready(state) {
                    buttons.push(Control::new(
                        "view",
                        "Full details",
                        Action::Viewing,
                    ));
                } else if crate::domains::library::startup::error(state)
                    .is_some()
                {
                    buttons.push(Control::new(
                        "retry",
                        "Retry library",
                        Action::RetryLibrary,
                    ));
                }
            }
            _ => {}
        }
    } else if !details {
        if s.previous.len() > 1 {
            buttons.push(Control::new(
                "previous",
                "Previous",
                Action::Previous,
            ));
        }
        if s.next.is_some() {
            buttons.push(Control::new("next", "Next", Action::Next));
        }
    }
    buttons.push(Control::new("refresh", "Refresh", Action::Refresh));
    if playback::uncertain(state) {
        buttons.push(Control::new("save", "Retry save", Action::Retry));
    }
    buttons
}

pub(crate) fn browse_targets(state: &State) -> Vec<nav::Target> {
    let Some(s) = active(state) else {
        return vec![];
    };
    let scale = state.domains.ui.state.size_provider.scale;
    let (geo, inset) = geometry(state, s.mode);
    let mut results = Vec::new();
    let mut x = inset;
    let mut y = 72.0 * scale;
    for control in controls(state, s) {
        let width = (control.label.chars().count() as f32 * 12. + 40.) * scale;
        if x + width > tenfoot::content_width(state) - inset && x > inset {
            x = inset;
            y += 64.0 * scale;
        }
        if control.enabled(s) {
            results.push(nav::Target::new(
                control.key(),
                FocusRect::new(x, y, width, 56. * scale),
                s.click(control.action),
            ));
        }
        x += width + 8. * scale;
    }
    if let Some(page) = &s.page {
        for (i, title) in page.titles.iter().enumerate() {
            let left = (i % geo.columns) as f32 * (geo.card_width + geo.gap);
            let top = (i / geo.columns) as f32 * geo.row_height;
            let mut target = nav::Target::new(
                card_key(i),
                FocusRect::new(
                    inset + left,
                    y + 64. * scale + top,
                    geo.card_width,
                    geo.card_height,
                ),
                s.click(Action::Detail(title.target.item.clone())),
            );
            target.reveal = Some((GRID, false, top));
            target.horizontal_ends = Some((
                i % geo.columns == 0,
                (i + 1) % geo.columns == 0 || i + 1 == page.titles.len(),
            ));
            results.push(target);
        }
    }
    results
}

pub(crate) fn library_content(state: &State) -> Element<'_, UiMessage> {
    let Some(s) = active(state) else {
        return Space::new().into();
    };
    let scale = state.domains.ui.state.size_provider.scale;
    let (geo, inset) = geometry(state, s.mode);
    let horizontal = iced::Padding::ZERO.left(inset).right(inset);
    let bar = row(controls(state, s)
        .into_iter()
        .map(|control| control.view(state, s)))
    .spacing(8. * scale)
    .wrap();
    let mut body =
        column![container(bar).padding(horizontal)].spacing(8. * scale);
    if let Some(notice) = &s.notice {
        body = body.push(container(caption(notice)).padding(horizontal));
    }
    if playback::uncertain(state) {
        body = body.push(
            container(caption("A previous save is waiting for confirmation."))
                .padding(horizontal),
        );
    }
    if s.busy {
        body = body.push(container(caption("Loading…")).padding(horizontal));
    }
    if let Some(detail) = &s.detail {
        let title = &detail.summary;
        let mut facts =
            column![caption(kind(&title.kind)), text(&title.title).size(30)]
                .spacing(12);
        if let Some(date) = &detail.published_on {
            facts = facts.push(caption(date))
        }
        if let Some(album) = &detail.album {
            facts = facts.push(text(album))
        }
        for credit in detail.credits.iter().take(5) {
            facts = facts
                .push(caption(format!("{} · {}", credit.role, credit.name)))
        }
        for choice in detail.choices.iter().take(4) {
            facts = facts.push(caption(format!(
                "{}{}",
                choice.label.as_deref().unwrap_or(
                    match choice.content.as_str() {
                        "audio_video" => "Video with audio",
                        "video" => "Video",
                        "audio" => "Audio",
                        "text" => "Text",
                        "pages" => "Pages",
                        _ => "Media",
                    }
                ),
                if !choice.available {
                    " · Unavailable"
                } else if !choice.playable {
                    " · Unsupported playback"
                } else {
                    ""
                }
            )));
        }

        if !title.available {
            facts = facts.push(caption("This source is unavailable."));
        } else if !playback::supported(state) {
            facts = facts.push(caption(
                "Playback requires the embedded player and a compatible display.",
            ));
        } else if !playback::can_start(state) {
            facts = facts.push(caption(
                "Finish the current session or pending save before playing.",
            ));
        } else if detail.choices.iter().all(|choice| !choice.playable) {
            facts =
                facts.push(caption("No supported playback for this title."));
        }
        let width = state.window_size.width.min(1280. * scale);
        let art_width = (width - 2. * inset).clamp(1., 300. * scale);
        let art = s.art_view(title, art_width, art_width * 1.15);
        let section: Element<UiMessage> = if width < 720. * scale {
            column![art, facts].spacing(16. * scale).into()
        } else {
            row![art, facts.width(Length::Fill)]
                .spacing(24. * scale)
                .into()
        };
        body = body.push(
            scrollable(container(section).padding(horizontal))
                .height(Length::Fill),
        );
    } else if let Some(page) = &s.page {
        if page.titles.is_empty() {
            let owner =
                s.controls.scan && s.controls.owned.contains(&page.library);
            body = body.push(
                container(caption(if owner {
                    "No videos yet. Start a scan in Settings under Libraries."
                } else {
                    "No videos yet."
                }))
                .padding(horizontal),
            );
        } else {
            let visit = s.token();
            body = body.push(library_surface::view::surface_indexed_inset(
                page.titles.len(),
                &s.grid,
                geo,
                inset,
                |index, geo| card(state, s, index, &page.titles[index], geo),
                move |viewport| {
                    UiMessage::Catalog(Message::Scrolled(visit, viewport))
                },
            ));
        }
    }
    body.width(Length::Fill).height(Length::Fill).into()
}
