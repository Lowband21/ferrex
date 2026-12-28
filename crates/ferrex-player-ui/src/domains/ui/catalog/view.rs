//! Desktop controls for a single checked visit. Only in-memory cover handles
//! enter Iced and no item fields are written to the shell's saved routes.
use super::*;
use crate::domains::ui::theme::{Button, MediaServerTheme, cover};
use ferrex_player_kit::{Icon, action, picture};
use iced::{
    ContentFit, Element, Length, Size,
    widget::{Space, button, column, container, row, scrollable, text},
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
    widgets::keyboard_action::{Ring, keyboard_action_with_ring},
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

impl Surface {
    pub(super) fn click(&self, action: Action) -> UiMessage {
        UiMessage::Catalog(Message::Click(self.token(), action))
    }

    fn art_view(
        &self,
        title: &CatalogTitle,
        size: Size,
    ) -> Element<'static, UiMessage> {
        let corner = picture::corner(size);
        if let Some(handle) = title
            .cover_path
            .as_ref()
            .and_then(|path| self.covers.get(path))
        {
            // It keeps its shape and leaves some of its place empty, so that
            // the corners are its own.
            let picture = image(handle.clone())
                .content_fit(ContentFit::Contain)
                .expand(true)
                .border_radius(corner);
            container(picture)
                .center_x(size.width)
                .center_y(size.height)
                .into()
        } else {
            container(crate::common::ui_utils::icon_text_with_size(
                Icon::Video,
                32.,
            ))
            .center_x(size.width)
            .center_y(size.height)
            .style(cover(corner))
            .into()
        }
    }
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
    let place = Size::new(width, art_height);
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
        content = content.push(s.art_view(title, place));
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
            .style(cover(library_surface::view::corner(state)))
            .into();
    }
    let primary =
        button(container(content).width(width).height(height).clip(true))
            .padding(0)
            .on_press(message.clone())
            .style(Button::Text.style());
    let id = nav::widget_id(&key);
    let corner = picture::corner(place);
    // Television has a frame of its own around the card.
    let ring = if tv {
        Ring::Inside { corner }
    } else {
        Ring::Around { corner }
    };
    let result = keyboard_action_with_ring(primary, message, scale, id, ring);
    if tv {
        let corner = components::frame_corner(place, scale);
        components::frame(result, nav::focused(state, &key), corner, scale)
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
    /// The sign of what only helps beside the videos.
    fn sign(&self) -> Option<Icon> {
        match self.action {
            Action::Back | Action::Previous => Some(Icon::ArrowLeft),
            Action::Next => Some(Icon::ArrowRight),
            Action::Refresh | Action::RetryLibrary | Action::Retry => {
                Some(Icon::RefreshCw)
            }
            _ => None,
        }
    }
    fn view(self, state: &State, s: &Surface) -> Element<'static, UiMessage> {
        let sizes = &state.domains.ui.state.size_provider;
        let scale = sizes.scale;
        let key = self.key();
        let enabled = self.enabled(s);
        let sign = self.sign();
        let message = s.click(self.action);
        let id = nav::widget_id(&key);
        if !state.interface_mode.is_tenfoot() {
            let action = action(&sizes.kit(), self.label)
                .id(id)
                .on_press_maybe(enabled.then_some(message));
            return match sign {
                Some(sign) => action.bare().icon(sign),
                None if self.primary => action.lead(),
                None => action,
            }
            .into();
        }
        if enabled {
            let (word, focused) = (self.label, nav::focused(state, &key));
            return if self.primary {
                components::leading_action(word, id, message, focused, scale)
            } else {
                components::action(word, id, message, false, focused, scale)
            };
        }
        let look = if self.primary {
            Button::Primary
        } else {
            Button::Secondary
        };
        button(text(self.label).size(16.0 * scale))
            .padding([10.0 * scale, 16.0 * scale])
            .style(look.style())
            .into()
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
        let place = Size::new(art_width, art_width * 1.15);
        let art = s.art_view(title, place);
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
            let place = SettingsSection::PersonalVideos.label();
            let words = if owner {
                format!(
                    "No videos yet. Look for new ones in Settings under {place}."
                )
            } else {
                "No videos yet.".to_owned()
            };
            body = body.push(container(caption(words)).padding(horizontal));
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
