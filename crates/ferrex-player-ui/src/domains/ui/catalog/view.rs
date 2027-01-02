//! Desktop controls for a single checked visit. Only in-memory cover handles
//! enter Iced and no item fields are written to the shell's saved routes.
use super::*;
use crate::domains::ui::theme::{Button, cover};
use ferrex_player_kit::{Icon, action, picture, word};
use iced::{
    ContentFit, Element, Length, Size,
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
    widgets::keyboard_action::{Ring, keyboard_action_with_ring},
};

pub(super) mod detail;
#[cfg(all(feature = "mpv-vulkan-composited", target_os = "linux"))]
pub mod service_trial;

pub(super) fn kind(code: &str) -> &str {
    match code {
        "film.movie" => "Movie",
        "tv.series" => "Series",
        "tv.franchise" => "Franchise",
        "tv.season" => "Season",
        "tv.episode" => "Episode",
        "personal.video" => "Personal video",
        "creator.upload" => "Upload",
        "music.recording" => "Recording",
        "music.release" => "Album",
        "music.artist" => "Artist",
        "music.genre" => "Genre",
        "music.folder" => "Folder",
        "audio.book" => "Audiobook",
        "podcast.episode" => "Podcast episode",
        "book.volume" => "Book",
        "comic.volume" => "Comic",
        "photo.image" => "Photo",
        _ => "Video",
    }
}
fn caption<'a>(value: impl Into<String>) -> iced::widget::Text<'a> {
    text(value.into()).size(15).color(word::soft())
}

impl Surface {
    pub(super) fn click(&self, action: Action) -> UiMessage {
        UiMessage::Catalog(Message::Click(self.token(), action))
    }

    pub(super) fn art_view(
        &self,
        title: &CatalogTitle,
        size: Size,
    ) -> Element<'static, UiMessage> {
        self.album_view(title, size, None)
    }

    pub(super) fn album_view(
        &self,
        title: &CatalogTitle,
        size: Size,
        album: Option<&str>,
    ) -> Element<'static, UiMessage> {
        let handle = title
            .cover_path
            .as_ref()
            .and_then(|path| self.covers.get(path));
        scoped_cover(title, size, handle, self.pictures.pending(title), album)
    }
}

pub(super) fn scoped_cover(
    title: &CatalogTitle,
    size: Size,
    handle: Option<&iced::widget::image::Handle>,
    pending: bool,
    album: Option<&str>,
) -> Element<'static, UiMessage> {
    let corner = picture::corner(size);
    if let Some(handle) = handle {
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
    } else if pending {
        container(Space::new())
            .width(size.width)
            .height(size.height)
            .style(cover(corner))
            .into()
    } else if title.kind.starts_with("music.") && title.kind != "music.folder" {
        let name = album
            .filter(|a| title.kind == "music.recording" && !a.trim().is_empty())
            .unwrap_or(&title.title);
        crate::domains::ui::widgets::image_for::album_tile(name, size, corner)
    } else {
        container(crate::common::ui_utils::icon_text_with_size(
            if title.kind == "music.folder" {
                Icon::Folder
            } else {
                Icon::Video
            },
            32.,
        ))
        .center_x(size.width)
        .center_y(size.height)
        .style(cover(corner))
        .into()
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
    let place = if title.kind.starts_with("music.") {
        let side = width.min(art_height);
        Size::new(side, side)
    } else {
        Size::new(width, art_height)
    };
    let title_size = if tv {
        22.0
    } else if wide {
        20.0
    } else {
        16.0
    };
    let metadata = if title.available && title.gap_from.is_some() {
        "Numbering gap"
    } else if title.available {
        title.byline.as_deref().unwrap_or_else(|| kind(&title.kind))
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
            .color(word::soft()),
        );
    if wide && !tv {
        let mut actions = row![].spacing(8. * scale);
        if title.available
            && (matches!(
                title.kind.as_str(),
                "personal.video" | "music.recording"
            ) || ((s.local_video()
                || (s.video_profile() && viewing::ready(state)))
                && matches!(title.kind.as_str(), "film.movie" | "tv.episode")))
            && playback::title_ready(state, title)
            && playback::can_select(state)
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

fn ordering_label(code: &str) -> Option<(&'static str, &'static str)> {
    Some(match code {
        "album" => ("album", "Tracks"),
        "videos" => ("videos", "Videos"),
        "songs" => ("songs", "Songs"),
        "albums" => ("albums", "Albums"),
        "folders" => ("folders", "Folders"),
        "music_videos" => ("music_videos", "Music videos"),
        "season" => ("season", "Seasons"),
        "episode" => ("episode", "Episodes"),
        "story" => ("story", "Story order"),
        "disc" => ("disc", "Disc order"),
        "release" => ("release", "Release order"),
        "broadcast" => ("broadcast", "Broadcast order"),
        "chronological" => ("chronological", "Chronological order"),
        "absolute" => ("absolute", "Absolute order"),
        "extras" => ("extras", "Optional extras"),
        _ => return None,
    })
}

fn controls(state: &State, s: &Surface) -> Vec<Control> {
    let mut buttons = Vec::new();
    if s.transfer.visible {
        buttons.push(Control::new("back", "Back", Action::Back));
        return buttons;
    }
    if s.room_controls {
        let count = s
            .detail
            .as_ref()
            .and_then(|detail| detail.media.as_ref())
            .map_or(0, |m| m.rooms.len());
        if let Some((_, to)) = &s.room_replacement {
            buttons.push(Control::new("back", "Cancel", Action::Back));
            if to.is_some() && count > 2 {
                buttons.push(Control::new(
                    "change-destination",
                    "Change destination",
                    Action::ChooseDestination,
                ));
            }
            buttons.push(Control::new(
                "confirm-room",
                if to.is_some() {
                    "Move queue"
                } else {
                    "Replace and play"
                },
                Action::ConfirmRoom,
            ));
            return buttons;
        }
        buttons.push(Control::new("back", "Back", Action::Back));
        if let Some(room) = s.selected_room() {
            if count > 1 {
                buttons.push(Control::new(
                    "room",
                    "Change room",
                    Action::SelectRoom,
                ));
                buttons.push(Control::new(
                    "transfer-room",
                    "Move room queue…",
                    Action::ChooseDestination,
                ));
            }
            for (id, label, command) in [
                ("room-add", "Add to room queue", RoomAction::Append),
                ("room-play", "Replace queue and play…", RoomAction::Replace),
                ("room-toggle", "Pause", RoomAction::Pause),
                ("room-resume", "Resume", RoomAction::Resume),
                ("room-prev", "Previous", RoomAction::Previous),
                ("room-next", "Next", RoomAction::Next),
                ("room-back", "Back 10 seconds", RoomAction::BackTen),
                ("room-forward", "Forward 10 seconds", RoomAction::ForwardTen),
                ("room-stop", "Stop", RoomAction::Stop),
                ("room-quieter", "Volume down", RoomAction::Quieter),
                ("room-louder", "Volume up", RoomAction::Louder),
            ] {
                if room.volume
                    || !matches!(
                        command,
                        RoomAction::Quieter | RoomAction::Louder
                    )
                {
                    buttons.push(Control::new(
                        id,
                        label,
                        Action::Room(room.clone(), command),
                    ));
                }
            }
        }
        return buttons;
    }
    if s.refining {
        buttons.push(Control::new("back", "Show results", Action::Back));
        for &(key, label) in s.refinements() {
            let mut control = Control::new(key, label, Action::Shelf(key));
            control.primary = s.shelf == key;
            buttons.push(control);
        }
        return buttons;
    }
    if s.lists.visible {
        buttons.push(Control::new("back", "Back", Action::Back));
        if s.lists.picked.is_some() {
            return buttons;
        }
        if let Some(list) = &s.lists.selected {
            buttons.push(
                Control::new(
                    "play-list",
                    if list
                        .access
                        .as_ref()
                        .is_some_and(|a| a.visibility == "private")
                    {
                        "Play on my devices"
                    } else if list.supports_group() {
                        "Play together"
                    } else {
                        "Play all"
                    },
                    Action::Lists(ListInput::Play(None)),
                )
                .primary(
                    playback::source_ready(state, !s.local_video())
                        && (playback::can_select(state)
                            || list.supports_group() && minimized(state)),
                ),
            );
            if s.controls.offline_days > 0
                && s.lists.page.as_ref().is_some_and(|p| !p.entries.is_empty())
            {
                buttons.push(Control::new(
                    "download-list",
                    "Download playlist",
                    Action::Download,
                ));
            }
            if list.editable() && !state.interface_mode.is_tenfoot() {
                buttons.push(Control::new(
                    "rename",
                    "Rename",
                    Action::Lists(ListInput::Rename),
                ));
                buttons.push(Control::new(
                    "delete",
                    if s.lists.confirming {
                        "Confirm delete"
                    } else {
                        "Delete playlist"
                    },
                    Action::Lists(ListInput::Delete),
                ));
            }
        } else if !state.interface_mode.is_tenfoot() {
            buttons.push(Control::new(
                "new-list",
                "New playlist",
                Action::Lists(ListInput::New),
            ));
            if s.sequence.lineup.current().is_some() {
                buttons.push(Control::new(
                    "save-list",
                    "Save queue",
                    Action::Lists(ListInput::SaveQueue),
                ));
            }
            buttons.push(Control::new(
                "smart-list",
                "Save smart playlist",
                Action::Lists(ListInput::Smart),
            ));
        }
        if s.lists.next.is_some() {
            buttons.push(Control::new(
                "more",
                "Next page",
                Action::Lists(ListInput::More),
            ));
        }
        buttons.push(Control::new(
            "all-lists",
            "All playlists",
            Action::Lists(ListInput::Index),
        ));
        return buttons;
    }
    if s.is_collection() {
        if s.controls.resume_queue
            && s.detail.is_none()
            && playback::can_select(state)
        {
            buttons.push(Control::new(
                "resume-queue",
                "Resume queue",
                Action::ResumeQueue,
            ));
            buttons.push(Control::new(
                "move-queue",
                "Move playback here",
                Action::MoveQueue,
            ));
        }
        let (label, input) = playlists::group::label(s)
            .map(|label| (label, ListInput::Group))
            .unwrap_or(("Playlists", ListInput::Index));
        buttons.push(Control::new("playlists", label, Action::Lists(input)));
        if s.controls.resume_queue
            && !state.interface_mode.is_tenfoot()
            && s.selected().is_some_and(|folder| folder.family == "music")
            && matches!(s.nav.visit().route, CatalogRoute::Titles { .. })
        {
            buttons.push(Control::new(
                "listening-data",
                "Listening data",
                Action::Transfer(exchange::Input::Show),
            ));
        }
        if state.catalog.downloads.present() {
            buttons.push(Control::new(
                "downloads",
                "Downloads",
                Action::Downloads,
            ));
        }
    }
    let details = matches!(s.nav.visit().route, CatalogRoute::Detail { .. });
    if details || matches!(s.nav.visit().route, CatalogRoute::Children { .. }) {
        buttons.push(Control::new("back", "Back", Action::Back));
    }
    if matches!(s.nav.visit().route, CatalogRoute::Titles { .. }) {
        if s.is_collection() {
            let mut filter = Control::new(
                "refine",
                s.refinement().unwrap_or("Browse by…"),
                Action::Refine,
            );
            filter.primary = s.refinement().is_some();
            buttons.push(filter);
        }
        for &(key, label) in s.shelves() {
            let mut control = Control::new(key, label, Action::Shelf(key));
            control.primary = key == s.shelf;
            buttons.push(control);
        }
    }
    if let Some(detail) = s.detail.as_ref() {
        let title = &detail.summary;
        if s.series_profile()
            && title.kind == "tv.series"
            && detail.media.as_ref().is_some_and(|n| n.viewer.is_some())
        {
            buttons.push(Control::new(
                "dialogue",
                "Change audio and subtitles",
                Action::Dialogue,
            ));
        }
        let playable = playback::ready(state, s)
            && playback::can_select(state)
            && detail.choices.iter().any(|c| c.playable);
        if s.video_profile()
            && s.controls.profile_downloads
            && s.controls.offline_days > 0
            && matches!(title.kind.as_str(), "film.movie" | "tv.episode")
            && detail
                .choices
                .iter()
                .find(|c| c.playable && c.available)
                .is_some_and(|c| c.whole_file)
        {
            buttons.push(Control::new(
                "download",
                "Download",
                Action::Download,
            ));
        }
        if s.is_collection() {
            let album = detail.orderings.iter().any(|k| k == "album");
            if s.controls.offline_days > 0
                && (album || detail.choices.iter().any(|c| c.playable))
            {
                buttons.push(Control::new(
                    "download",
                    if album { "Download album" } else { "Download" },
                    Action::Download,
                ));
            }
            if !detail.choices.is_empty() {
                let label = match detail.media.as_ref() {
                    Some(media) if !s.local_video() && !media.video => "Listen",
                    Some(_) if !s.local_video() => "Watch",
                    _ => "Play / resume",
                };
                let audio = title.kind == "music.recording"
                    && detail.media.as_ref().is_some_and(|m| !m.video);
                buttons.push(
                    Control::new("play", label, Action::Play(audio))
                        .primary(playable),
                );
                if !audio
                    || detail
                        .media
                        .as_ref()
                        .and_then(|m| m.viewer.as_ref()?.position_ms)
                        .is_some_and(|ms| ms > 0)
                {
                    buttons.push(Control {
                        enabled: playable,
                        ..Control::new(
                            "start",
                            if audio { "Resume track" } else { "From start" },
                            Action::Play(!audio),
                        )
                    });
                }
            }
            if !state.interface_mode.is_tenfoot()
                && let Some((label, action)) = watch::action_for(s)
            {
                buttons.push(Control::new("mark", label, action));
            }
            if play_order_ui::offered(state) && detail.summary.available
                || s.local_video()
                    && detail.collection_video.is_some()
                    && matches!(
                        detail.summary.kind.as_str(),
                        "film.movie" | "tv.series"
                    )
            {
                buttons.push(Control::new(
                    "collection",
                    "Save to collection",
                    Action::SaveCollection,
                ));
            }
            if let Some(v) =
                detail.media.as_ref().and_then(|n| n.viewer.as_ref())
            {
                buttons.push(Control::new(
                    "favorite",
                    if v.favorite { "Unfavorite" } else { "Favorite" },
                    Action::Favorite,
                ));
                let rating = match v.rating {
                    1 => "1 / 5",
                    2 => "2 / 5",
                    3 => "3 / 5",
                    4 => "4 / 5",
                    5 => "5 / 5",
                    _ => "Rate",
                };
                buttons.push(Control::new(
                    "rate",
                    rating,
                    Action::Rate((v.rating + 1) % 6),
                ));
                if s.local_video() {
                    buttons.push(Control::new(
                        "dialogue",
                        "Change audio and subtitles",
                        Action::Dialogue,
                    ));
                }
            }
            if title.kind.starts_with("music.") && title.kind != "music.folder"
            {
                buttons.push(Control::new(
                    "radio",
                    "Start radio",
                    Action::PlayOrder("radio"),
                ));
            }
            if title.kind.starts_with("music.")
                && detail.media.as_ref().is_none_or(|n| !n.video)
            {
                let quality = match s.audio_kbps {
                    Some(128) => "AAC 128 kbps",
                    Some(256) => "AAC 256 kbps",
                    _ => "Original quality",
                };
                buttons.push(Control::new("bitrate", quality, Action::Bitrate));
                buttons.push(Control::new(
                    "gain",
                    s.sequence.gain.label(),
                    Action::Gain,
                ));
                if state.interface_mode.is_tenfoot() {
                    let label = if s.sequence.spectrum {
                        "Spectrum on"
                    } else {
                        "Spectrum off"
                    };
                    buttons.push(Control::new(
                        "spectrum",
                        label,
                        Action::Spectrum,
                    ));
                }
            }
            if s.selected_room().is_some() {
                buttons.push(Control::new(
                    "open-room",
                    "Music Assistant",
                    Action::OpenRoom,
                ));
            }
            if let Some(scope) = crate::remote::party::order_scope(state)
                && title.available
                && detail
                    .choices
                    .iter()
                    .any(|choice| choice.playable && choice.available)
            {
                buttons.push(Control::new(
                    "play-next",
                    "Play options…",
                    Action::GroupNext(scope),
                ));
            } else if dock::accepts(state, s)
                || play_order_ui::offered(state) && detail.summary.available
            {
                if state.orders.has_items() || dock::accepts(state, s) {
                    buttons.push(Control::new(
                        "play-next",
                        "Play next",
                        Action::Enqueue(true),
                    ));
                }
                buttons.push(Control::new(
                    "add-queue",
                    "Add to queue",
                    Action::Enqueue(false),
                ));
            }
            if let Some((key, label)) = sequence::displayed(s, detail) {
                let enabled =
                    playback::ready(state, s) && playback::can_select(state);
                buttons.push(
                    Control::new("order-play", label, Action::PlayOrder(key))
                        .primary(enabled),
                );
                if let Some(label) = sequence::shuffle_label(s, key) {
                    buttons.push(Control {
                        enabled,
                        ..Control::new(
                            "shuffle-order",
                            label,
                            Action::ShuffleOrder(key),
                        )
                    });
                }
            }
            if s.local_video()
                && title.kind == "tv.series"
                && let Some(viewer) =
                    detail.media.as_ref().and_then(|m| m.viewer.as_ref())
            {
                buttons.push(Control::new(
                    "episode-titles",
                    if viewer.hide_episode_titles {
                        "Show unwatched titles and images"
                    } else {
                        "Hide unwatched titles and images"
                    },
                    Action::EpisodeTitles,
                ));
            }
            if s.local_video()
                && matches!(title.kind.as_str(), "tv.series" | "tv.franchise")
                && detail
                    .orderings
                    .iter()
                    .any(|o| !matches!(o.as_str(), "season" | "extras"))
            {
                buttons.push(Control::new(
                    "home-order",
                    if detail
                        .orderings
                        .iter()
                        .filter(|o| !matches!(o.as_str(), "season" | "extras"))
                        .count()
                        > 1
                    {
                        "Change Play and Up Next order"
                    } else {
                        "Use this order for Up Next"
                    },
                    Action::WatchOrder,
                ));
            }
            for (key, label) in
                detail.orderings.iter().filter_map(|o| ordering_label(o))
            {
                buttons.push(Control::new(key, label, Action::Ordered(key)));
            }
            if let Some(related) =
                detail.media.as_ref().and_then(|m| m.related.first())
            {
                let label = if detail.summary.kind == "music.release" {
                    "Other edition"
                } else if detail.summary.kind == "tv.episode" {
                    "Other version"
                } else if related.video {
                    "View video"
                } else {
                    "View recording"
                };
                buttons.push(Control::new(
                    "related",
                    label,
                    Action::Related(related.item.clone()),
                ));
            }
        } else {
            match catalog_action(&title.kind, title.available, true, true) {
                CatalogAction::Video | CatalogAction::Audio => {
                    buttons.push(
                        Control::new(
                            "play",
                            "Play / resume",
                            Action::Play(false),
                        )
                        .primary(playable),
                    );
                    buttons.push(Control {
                        enabled: playable,
                        ..Control::new(
                            "start",
                            "From start",
                            Action::Play(true),
                        )
                    });
                }
                CatalogAction::Viewing | CatalogAction::Episodes => {
                    if s.video_profile()
                        && matches!(
                            title.kind.as_str(),
                            "tv.episode" | "film.movie"
                        )
                        && viewing::ready(state)
                    {
                        buttons.push(
                            Control::new(
                                "play",
                                "Play / resume",
                                Action::Play(false),
                            )
                            .primary(playable),
                        );
                    }
                    if matches!(title.kind.as_str(), "tv.series" | "tv.season")
                    {
                        let series = title.kind == "tv.series";
                        if series && s.series_profile() {
                            if let Some((scheme, _)) =
                                sequence::preferred(detail)
                            {
                                buttons.push(Control::new(
                                    "home-order",
                                    match scheme {
                                        "absolute" => "Up Next · Absolute",
                                        "chronological" => {
                                            "Up Next · Chronological"
                                        }
                                        "disc" => "Up Next · Disc",
                                        "release" => "Up Next · Release",
                                        "broadcast" => "Up Next · Broadcast",
                                        _ => "Up Next · Story",
                                    },
                                    Action::WatchOrder,
                                ));
                            }
                            for (key, label) in detail
                                .orderings
                                .iter()
                                .filter(|o| *o != "season")
                                .filter_map(|o| ordering_label(o))
                            {
                                buttons.push(Control::new(
                                    key,
                                    label,
                                    Action::Ordered(key),
                                ));
                            }
                        }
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

mod listening;
pub(crate) use listening::playlist_fields;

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
    if s.room_controls {
        return results;
    }
    if s.lists.visible || s.refining {
        let actions: Vec<_> = if s.refining {
            (0..s.page.as_ref().map_or(0, |p| p.terms.len()))
                .map(Action::ChooseTerm)
                .collect()
        } else {
            list_rows(s)
                .into_iter()
                .map(|(_, input)| Action::Lists(input))
                .collect()
        };
        for (i, action) in actions.into_iter().enumerate() {
            let top = i as f32 * 60.0 * scale;
            let mut target = nav::Target::new(
                list_key(i),
                FocusRect::new(
                    inset,
                    y + 70.0 * scale + top,
                    tenfoot::content_width(state) - 2.0 * inset,
                    56.0 * scale,
                ),
                s.click(action),
            );
            target.reveal = Some((LIST_ROWS, false, top));
            results.push(target);
        }
        return results;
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

pub(super) fn tools(state: &State, s: &Surface) -> Vec<(&'static str, Action)> {
    controls(state, s)
        .into_iter()
        .filter_map(|control| {
            matches!(
                control.action,
                Action::Retry
                    | Action::Refresh
                    | Action::Downloads
                    | Action::Transfer(_)
                    | Action::MoveQueue
                    | Action::ResumeQueue
            )
            .then_some((control.label, control.action))
        })
        .chain(s.can_draft_from_browse().then_some((
            "New smart playlist…",
            Action::Lists(ListInput::Draft),
        )))
        .collect()
}

pub(crate) fn library_content(state: &State) -> Element<'_, UiMessage> {
    if let Some(content) = desktop::content(state) {
        return content;
    }

    let Some(s) = active(state) else {
        return Space::new().into();
    };
    if detail::shows(state, s) {
        let kit = state.domains.ui.state.size_provider.kit();
        return ferrex_player_kit::over(
            detail::view(state, s),
            watch::question(&kit, s),
        );
    }
    let scale = state.domains.ui.state.size_provider.scale;
    let (geo, inset) = geometry(state, s.mode);
    let horizontal = iced::Padding::ZERO.left(inset).right(inset);
    if !state.interface_mode.is_tenfoot()
        && s.is_collection()
        && (s.lists.visible || s.room_controls || s.transfer.visible)
    {
        return listening::view(state, s, horizontal);
    }
    let bar = row(controls(state, s)
        .into_iter()
        .map(|control| control.view(state, s)))
    .spacing(8. * scale)
    .wrap();
    let mut body =
        column![container(bar).padding(horizontal)].spacing(8. * scale);
    if s.room_controls {
        let heading = if let Some((source, to)) = &s.room_replacement {
            match to {
                Some(dest) => format!(
                    "Move playback from {} and replace the queue in {}?",
                    source.name, dest.name
                ),
                None => format!(
                    "Replace the current queue in {} with this selection?",
                    source.name
                ),
            }
        } else if let Some(room) = s.selected_room() {
            format!("Music Assistant · {}", room.name)
        } else {
            "Room no longer available".into()
        };
        body = body.push(
            container(text(heading).size(26.0 * scale)).padding(horizontal),
        );
        if let Some(detail) = &s.detail {
            body = body.push(
                container(caption(format!(
                    "Selected · {}",
                    detail.summary.title
                )))
                .padding(horizontal),
            );
        }
        if let Some(note) = &s.notice {
            body =
                body.push(container(caption(note.clone())).padding(horizontal));
        }
        return body.height(Length::Fill).into();
    }
    if s.transfer.visible {
        let kit = state.domains.ui.state.size_provider.kit();
        return body
            .push(exchange::view(&kit, s))
            .height(Length::Fill)
            .into();
    }
    if s.lists.visible {
        return body
            .push(
                container(list_panel(state, s))
                    .padding(horizontal)
                    .height(Length::Fill),
            )
            .height(Length::Fill)
            .into();
    }
    if (s.is_collection() || s.video_profile())
        && !state.interface_mode.is_tenfoot()
        && matches!(s.nav.visit().route, CatalogRoute::Titles { .. })
    {
        let search = text_input(
            s.refinement().map_or(
                "Search this library",
                |_| "Find a name in this category",
            ),
            &s.search,
        )
        .on_input(move |value| s.click(Action::Search(value)))
        .on_submit(s.click(Action::Shelf(s.shelf)))
        .padding(9)
        .width(Length::Fill);
        let find =
            action(&state.domains.ui.state.size_provider.kit(), "Search")
                .on_press(s.click(Action::Shelf(s.shelf)));
        body = body.push(
            container(row![search, find].spacing(8. * scale))
                .padding(horizontal),
        );
    }
    if s.refining {
        let mut rows = column![].spacing(4.0 * scale);
        let choices = s
            .page
            .as_ref()
            .map_or(&[][..], |page| page.terms.as_slice());
        rows = rows.push(caption(if s.busy {
            "Loading…"
        } else if s.refinement().is_none() {
            "Choose a category to explore this library."
        } else if choices.is_empty() {
            "No matching tags. Try a different name or category."
        } else {
            "Choose a name to see matching titles."
        }));
        for (i, name) in choices.iter().enumerate() {
            rows = rows.push(list_button(
                s,
                scale,
                i,
                name.clone(),
                Action::ChooseTerm(i),
            ));
        }
        return body
            .push(
                container(
                    scrollable(rows)
                        .id(iced::widget::Id::new(LIST_ROWS))
                        .height(Length::Fill),
                )
                .padding(horizontal),
            )
            .height(Length::Fill)
            .into();
    }
    if let Some(label) = s.refinement()
        && matches!(s.nav.visit().route, CatalogRoute::Titles { .. })
    {
        let description = if s.submitted.is_empty() {
            label.to_owned()
        } else {
            format!("{label} · {}", s.submitted)
        };
        body = body.push(container(caption(description)).padding(horizontal));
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
        if let Some(media) = &detail.media {
            if let Some(v) = &media.viewer {
                if v.plays > 0 {
                    facts = facts
                        .push(caption(format!("{} completed plays", v.plays)));
                }
                if let Some(ms) = v.position_ms.filter(|ms| {
                    *ms > 0
                        && (!v.finished
                            || !detail.summary.kind.starts_with("music."))
                }) {
                    facts = facts.push(caption(format!(
                        "Resume at {}:{:02}",
                        ms / 60000,
                        ms / 1000 % 60
                    )));
                }
            }
            if let Some(room) = s.selected_room() {
                facts = facts
                    .push(text(format!("Music Assistant · {}", room.name)));
            }
            if let Some(series) = &media.series {
                facts = facts.push(text(series));
            }
            if !media.aliases.is_empty() {
                facts = facts.push(caption(media.aliases.join(" · ")));
            }
            if let Some(synopsis) = &media.synopsis {
                facts = facts.push(text(synopsis).size(16));
            }
            if let Some(label) = &media.episode {
                let season = media
                    .season
                    .map(|n| format!("Season {n} · "))
                    .unwrap_or_default();
                let absolute = media
                    .absolute
                    .as_deref()
                    .filter(|v| *v != label.as_str())
                    .map(|n| format!(" · Absolute {n}"))
                    .unwrap_or_default();
                facts = facts.push(caption(format!(
                    "{season}Episode {label}{absolute}"
                )));
            }
            if let Some(track) = media.track {
                let disc = media
                    .disc
                    .map(|n| format!("Disc {n} · "))
                    .unwrap_or_default();
                facts = facts.push(caption(format!("{disc}Track {track}")));
            }
            for line in [
                media.descriptors.join(" · "),
                media.genres.join(" · "),
                media.quality.clone(),
            ] {
                if !line.is_empty() {
                    facts = facts.push(caption(line));
                }
            }
            if let Some(viewer) = media.viewer.as_ref()
                && let Some(code) = viewer
                    .dialogue
                    .as_deref()
                    .or(viewer.inherited_dialogue.as_deref())
                && let Some(choice) = ferrex_presentation::dialogue::choices(
                    &media.languages,
                    &media.subtitles,
                    Some(code),
                )
                .into_iter()
                .find(|c| c.code.as_deref() == Some(code))
            {
                let source = if viewer.dialogue.is_some() {
                    "Selected"
                } else {
                    "Inherited"
                };
                facts =
                    facts.push(caption(format!("{source} · {}", choice.label)));
            }
            for (label, values) in
                [("Audio", &media.languages), ("Subtitles", &media.subtitles)]
            {
                if !values.is_empty() {
                    facts = facts.push(caption(format!(
                        "{label} · {}",
                        values.join(", ")
                    )));
                }
            }
            for (index, link) in detail.themes.iter().enumerate() {
                let by = link
                    .song
                    .byline
                    .as_deref()
                    .map(|line| format!(" · {line}"))
                    .unwrap_or_default();
                facts = facts.push(
                    button(text(format!(
                        "Music · {} · {}{by}",
                        link.role, link.song.title
                    )))
                    .style(Button::Text.style())
                    .on_press(s.click(Action::Theme(index))),
                );
            }
            for related in &media.related {
                let mode = if detail.summary.kind == "music.release" {
                    "Edition"
                } else if detail.summary.kind == "tv.episode" {
                    "Version"
                } else if related.video {
                    "Video"
                } else {
                    "Audio"
                };
                let timing = if detail.summary.kind == "music.release" {
                    "View track list"
                } else if related.same_timeline {
                    "Linked timing"
                } else {
                    "Separate cut"
                };
                facts = facts.push(
                    button(text(format!(
                        "{mode} · {} · {timing}",
                        related.title
                    )))
                    .style(Button::Text.style())
                    .on_press(s.click(Action::Related(related.item.clone()))),
                );
            }
        }
        for credit in &detail.credits {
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
        } else if !detail.orderings.is_empty() && detail.choices.is_empty() {
            // A group has its own navigation and no playable rendition.
        } else if playback::can_select(state) && !playback::ready(state, s) {
            facts = facts.push(caption(playback::unavailable(s, detail)));
        } else if dock::accepts(state, s) {
            facts = facts.push(caption(
                "Choose where to add this to the playing queue.",
            ));
        } else if !playback::can_select(state) {
            facts = facts.push(caption(
                "Finish the current session or pending save before playing.",
            ));
        } else if detail.choices.iter().all(|choice| !choice.playable) {
            facts =
                facts.push(caption("No supported playback for this title."));
        }
        let width = state.window_size.width.min(1280. * scale);
        let art_width = (width - 2. * inset).clamp(1., 300. * scale);
        let place = Size::new(
            art_width,
            art_width
                * if title.kind.starts_with("music.") {
                    1.
                } else {
                    1.15
                },
        );
        let art = s.album_view(title, place, detail.album.as_deref());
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
            let words = if s.is_collection() || s.video_profile() {
                if s.submitted.is_empty()
                    && s.local_video()
                    && (owner
                        || state.permission_checker().can_scan_libraries())
                {
                    "No titles in this view. After scanning, open Review in the server console to approve new releases.".to_owned()
                } else if s.submitted.is_empty() {
                    "No titles here yet. Check the library scan or choose another view.".to_owned()
                } else {
                    "No matches in this view.".to_owned()
                }
            } else if owner {
                format!(
                    "No videos yet. Look for new ones in Settings under {place}."
                )
            } else {
                "No videos yet.".to_owned()
            };
            body = body.push(container(caption(words)).padding(horizontal));
        } else if !state.interface_mode.is_tenfoot()
            && (s.shelf == "songs"
                || matches!(s.nav.visit().route, CatalogRoute::Children { ref scheme, .. } if scheme == "album" || scheme == "songs"))
            && page.titles.iter().all(|t| t.kind == "music.recording")
        {
            let mut rows = column![].spacing(4. * scale);
            for title in &page.titles {
                let mut credit = column![text(&title.title).size(17. * scale)]
                    .spacing(3. * scale);
                if let Some(line) = &title.byline {
                    credit =
                        credit.push(caption(line.clone()).size(14. * scale));
                }
                let mut line = row![
                    s.art_view(title, Size::new(44. * scale, 44. * scale)),
                    button(credit)
                        .style(Button::Text.style())
                        .on_press(
                            s.click(Action::Detail(title.target.item.clone()))
                        )
                        .width(Length::Fill),
                ]
                .spacing(12. * scale)
                .align_y(iced::Alignment::Center);
                if title.available
                    && playback::title_ready(state, title)
                    && playback::can_select(state)
                {
                    line = line.push(button("Listen").on_press(
                        s.click(Action::PlayTitle(title.target.item.clone())),
                    ));
                }
                rows = rows.push(line);
            }
            let visit = s.token();
            body = body.push(
                scrollable(container(rows).padding(horizontal))
                    .id(s.grid.scroll_id.clone())
                    .on_scroll(move |viewport| {
                        UiMessage::Catalog(Message::Scrolled(visit, viewport))
                    })
                    .height(Length::Fill),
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

const LIST_ROWS: &str = "catalog-playlist-rows";

fn list_key(index: usize) -> crate::common::focus::SemanticFocusKey {
    nav::key("catalog-playlist", index.to_string(), "activate")
}

fn list_rows(s: &Surface) -> Vec<(String, ListInput)> {
    if s.lists.picked.is_some() {
        return vec![
            ("Join".into(), ListInput::Play(None)),
            ("Play on my own".into(), ListInput::Solo),
            ("Cancel".into(), ListInput::Back),
        ];
    }
    let Some(page) = &s.lists.page else {
        return Vec::new();
    };
    if s.lists.selected.is_some() {
        page.entries
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let status = if row.title.available {
                    ""
                } else {
                    " · Unavailable"
                };
                (
                    match &row.title.byline {
                        Some(info) => {
                            format!("{} · {info}{status}", row.title.title)
                        }
                        None => format!("{}{status}", row.title.title),
                    },
                    ListInput::Play(Some(i)),
                )
            })
            .collect()
    } else {
        page.lists
            .iter()
            .enumerate()
            .map(|(i, list)| {
                let label = if list.rule.is_some()
                    || list.access.as_ref().is_some_and(|a| a.smart)
                {
                    " · Smart"
                } else if list.imported {
                    " · Imported"
                } else {
                    ""
                };
                let audience = list.access.as_ref().map_or("", |a| {
                    match a.visibility.as_str() {
                        "public" => " · Public",
                        "shared" => " · Shared",
                        _ => "",
                    }
                });
                (
                    format!("{}{label}{audience}", list.name),
                    ListInput::Open(i),
                )
            })
            .collect()
    }
}

fn list_button(
    s: &Surface,
    scale: f32,
    i: usize,
    name: String,
    action: Action,
) -> Element<'static, UiMessage> {
    let key = list_key(i);
    let message = s.click(action);
    let primary = button(text(name).size(17.0 * scale))
        .width(Length::Fill)
        .height(56.0 * scale)
        .padding(10.0 * scale)
        .style(Button::Text.style())
        .on_press_maybe((!s.busy).then_some(message.clone()));
    let cell = keyboard_action_with_ring(
        primary,
        message,
        scale,
        nav::widget_id(&key),
        Ring::Around {
            corner: 8.0 * scale,
        },
    );

    cell.into()
}

fn list_panel<'a>(state: &'a State, s: &'a Surface) -> Element<'a, UiMessage> {
    let scale = state.domains.ui.state.size_provider.scale;
    let tv = state.interface_mode.is_tenfoot();
    let list = s.lists.selected.as_ref();
    let add = s.detail.as_ref().filter(|d| !d.choices.is_empty());
    let heading = list.map_or("Playlists", |l| &l.name);
    let mut body =
        column![text(heading).size(26.0 * scale)].spacing(10.0 * scale);
    let choice = s
        .lists
        .picked
        .and_then(|i| s.lists.page.as_ref()?.entries.get(i));
    if let Some(picked) = choice {
        body=body.push(caption(picked.title.title.clone()))
            .push(caption("Join at the group’s current track, or start here on this device. Joining won’t change what others hear."));
    } else if let Some(list) = list
        && let Some(access) = list.access.as_ref()
    {
        use ferrex_player_api::sharing::SharingVisibility;
        let visibility = match access.visibility.as_str() {
            "public" => SharingVisibility::Public,
            "shared" => SharingVisibility::Shared,
            _ => SharingVisibility::Private,
        };
        if let Some(target) = super::sharing_playlist(state) {
            body = body.push(crate::domains::ui::sharing::entry(
                state,
                target,
                &list.name,
                Some(visibility),
                !s.busy,
            ));
        }
        if access.smart {
            body=body.push(caption(if access.owner{
                "Sharing uses your current filters at each group start. The changing track list can reveal what you listen to."
            }else{"The owner’s filters set the order when the group starts."}));
        }
        {
            let mode = if access.visibility == "private" {
                "My devices"
            } else if access.shared_progress {
                "Shared controls"
            } else {
                "First listener controls playback"
            };
            let history = if access.record_listens {
                "Library history"
            } else {
                "Independent history"
            };
            body = body.push(caption(format!("{mode} · {history}")));
        }
    }
    if choice.is_none() && !tv && list.is_none_or(|l| l.editable()) {
        body = body.push(
            text_input("Playlist name", &s.lists.name)
                .on_input(move |value| {
                    s.click(Action::Lists(ListInput::Name(value)))
                })
                .padding(9)
                .width(Length::Fill),
        );
        if list.is_none() {
            if let Some(detail) = add {
                body = body.push(caption(format!(
                    "Add {} to a new or existing playlist.",
                    detail.summary.title
                )));
            }
            let query = s.search.trim();
            let suffix = if query.is_empty() {
                String::new()
            } else {
                format!(" matching “{query}”")
            };
            let view = match s.shelf {
                "library" | "albums" | "artists" | "folders" | "series"
                | "franchises" => {
                    if s.local_video() {
                        "playable titles"
                    } else {
                        "songs"
                    }
                }
                other => other,
            };
            body =
                body.push(caption(format!("Smart playlist · {view}{suffix}")));
        }
    }
    if let Some(note) = &s.notice {
        body = body.push(caption(note.clone()));
    }
    if s.busy {
        body = body.push(caption("Loading…"));
    }
    let mut rows = column![].spacing(4.0 * scale);
    let contents = list_rows(s);
    if contents.is_empty() && !s.busy {
        rows = rows.push(caption(if list.is_some_and(|p|p.supports_group()){
            "The saved list is empty. You can still join a group in progress."
        }else if list.is_some() {
            "This playlist is empty."
        } else {
            "No saved playlists yet."
        }));
    }
    for (i, (name, input)) in contents.into_iter().enumerate() {
        let cell = list_button(s, scale, i, name, Action::Lists(input));
        let mut line =
            row![container(cell).width(Length::Fill)].spacing(10.0 * scale);
        if choice.is_none() && !tv && !s.busy {
            if let Some(l) = list {
                if l.editable() && l.rule.is_none() {
                    if i > 0 {
                        line = line.push(button("Move up").on_press(
                            s.click(Action::Lists(ListInput::Earlier(i))),
                        ));
                    }
                    line = line.push(button("Remove").on_press(
                        s.click(Action::Lists(ListInput::Remove(i))),
                    ));
                }
            } else if add.is_some()
                && s.lists
                    .page
                    .as_ref()
                    .and_then(|v| v.lists.get(i))
                    .is_some_and(|l| l.rule.is_none() && l.editable())
            {
                line = line.push(
                    button("Add")
                        .on_press(s.click(Action::Lists(ListInput::Add(i)))),
                );
            }
        }
        rows = rows.push(line);
    }
    body.push(
        scrollable(rows)
            .id(iced::widget::Id::new(LIST_ROWS))
            .height(Length::Fill),
    )
    .into()
}
