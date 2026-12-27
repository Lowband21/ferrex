//! Approved personal-channel visual roles through native semantic tokens.
use super::{Message, PersonalState, model::*};
use crate::domains::ui::views::components::metadata::{self, Fact, fact};
use crate::{
    domains::ui::{
        theme,
        views::components::primitives::couch_helper,
        widgets::{
            image_for::image_for,
            keyboard_action::{
                couch_action_with_ring, keyboard_action_with_id,
            },
        },
    },
    infra::design_tokens::surfaces::SurfaceTokens,
    state::State,
};
use ferrex_model::{ImageSize, MediaID, SeriesID};
use ferrex_player_kit::{Icon, action, tone, word};
use ferrex_player_repository::{QualifiedMedia, QualifiedMediaQuery};
use iced::{
    Border, Color, Element, Font, Length, Theme,
    widget::{self, button, column, container, row, scrollable, text},
};
use rkyv::option::ArchivedOption;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub background: Color,
    pub panel: Color,
    pub raised: Color,
    pub ink: Color,
    pub muted: Color,
    pub accent: Color,
    pub line: Color,
}
impl Palette {
    pub fn panel(self, fill: Color) -> container::Style {
        container::Style {
            background: Some(fill.into()),
            text_color: Some(self.ink),
            ..Default::default()
        }
    }
}
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub root: &'a State,
    pub palette: Palette,
    pub bounds: iced::Size,
}
impl<'a> Context<'a> {
    pub fn measured(self, bounds: iced::Size) -> Self {
        Self { bounds, ..self }
    }
    pub fn short(self) -> bool {
        crate::domains::ui::channels::viewport_modes(self.root, self.bounds).1
    }
    pub fn new(root: &'a State) -> Self {
        let tokens =
            SurfaceTokens::from_sizes(&root.domains.ui.state.size_provider);
        Self {
            root,
            bounds: root.domains.ui.state.window_size,
            palette: Palette {
                background: tokens.background(tone::CANVAS),
                panel: tokens.surface(tone::PANEL),
                raised: tokens.surface_hover(tone::SELECTED),
                ink: tokens.primary(word::TEXT),
                muted: tokens.secondary(word::SOFT),
                accent: theme::design_accent(),
                line: tokens.border(tone::SEAM_STRONG),
            },
        }
    }
    /// Desktop already draws the selected background behind this page.
    /// Only the TV layout needs its own full-window fill. Keep the
    /// foreground and the opaque surfaces of cards and dialogs intact.
    pub fn page(self) -> container::Style {
        container::Style {
            background: self
                .root
                .interface_mode
                .is_tenfoot()
                .then_some(self.palette.background.into()),
            text_color: Some(self.palette.ink),
            ..Default::default()
        }
    }

    pub fn inset(self) -> f32 {
        let viewport = self
            .root
            .domains
            .ui
            .state
            .size_provider
            .viewport(self.bounds.width, self.bounds.height);
        self.scale(if viewport.design_height < 600.0 {
            14.0
        } else {
            28.0
        })
    }
    /// Editors share layout and controls on desktop and TV. Every scroll
    /// region on TV needs a stable target so moving focus reveals the field.
    pub fn tv_editor(self) -> bool {
        self.root.interface_mode.is_tenfoot()
            && if self.root.domains.ui.state.channels.personal_finite {
                self.root.domains.ui.state.channels.draft.is_some()
            } else {
                matches!(
                    self.root
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .presentation
                        .route,
                    Route::Sources(_)
                        | Route::Picker(_)
                        | Route::SourceSettings(..)
                        | Route::TurnSettings(_)
                )
            }
    }
    pub fn split(
        self,
        left: Element<'a, Message>,
        right: Element<'a, Message>,
        source_scroll: Option<iced::widget::Id>,
    ) -> Element<'a, Message> {
        let scroll =
            |content, id: Option<iced::widget::Id>, region: &'static str| {
                let view = scrollable(
                    container(content)
                        .padding(iced::Padding::ZERO.right(self.scale(16.)))
                        .width(Length::Fill),
                )
                .height(Length::Fill);
                match id {
                    Some(id) => view.id(id).on_scroll(|v| {
                        Message::SourcesScrolled(v.absolute_offset().y)
                    }),
                    None if self.tv_editor() => view.id(region),
                    None => view,
                }
            };
        if self.bounds.width < self.scale(820.0) {
            // One body keeps each editor control usable on short windows.
            // Nested proportional viewports leave only a few text lines visible.
            scroll(
                column![left, right].spacing(self.scale(24.0)).into(),
                source_scroll,
                "channel-form",
            )
            .into()
        } else {
            row![
                container(scroll(left, source_scroll, "channel-form-left"))
                    .width(Length::FillPortion(3))
                    .height(Length::Fill),
                container(scroll(right, None, "channel-form-right"))
                    .width(Length::FillPortion(2))
                    .height(Length::Fill)
            ]
            .spacing(self.scale(24.0))
            .height(Length::Fill)
            .into()
        }
    }
    pub fn scale(self, value: f32) -> f32 {
        self.root.domains.ui.state.size_provider.scale(value)
    }
    /// A size of the desktop, or what it takes to read the same on television.
    pub fn reading(self, size: f32) -> f32 {
        if self.tv_editor() {
            (size * 1.25).max(19.)
        } else {
            size
        }
    }
    pub fn label<'text>(
        self,
        value: impl text::IntoFragment<'text>,
        size: f32,
    ) -> widget::Text<'text> {
        let size = self.reading(size);
        text(value)
            .size(self.root.domains.ui.state.size_provider.scale_font(size))
            .color(self.palette.ink)
            .font(Font::with_name("Inter"))
            .shaping(text::Shaping::Advanced)
    }
    pub fn muted<'text>(
        self,
        value: impl text::IntoFragment<'text>,
        size: f32,
    ) -> widget::Text<'text> {
        self.label(value, size).color(self.palette.muted)
    }
    pub(crate) fn facts<'text, M: 'text>(
        self,
        items: impl IntoIterator<Item = Fact>,
        size: f32,
    ) -> Element<'text, M> {
        if self.root.interface_mode.is_tenfoot() {
            self.muted(metadata::plain(items), size).into()
        } else {
            metadata::facts(
                &self.root.domains.ui.state.size_provider.kit(),
                items,
            )
        }
    }
    pub(crate) fn explanation<'text, M: 'text>(
        self,
        value: impl text::IntoFragment<'text>,
        size: f32,
    ) -> Element<'text, M> {
        if self.root.interface_mode.is_tenfoot() {
            self.muted(value, size).into()
        } else {
            metadata::explanation(
                &self.root.domains.ui.state.size_provider.kit(),
                value,
            )
        }
    }
    pub fn action<'text>(
        self,
        title: impl text::IntoFragment<'text>,
        message: Message,
        enabled: bool,
        primary: bool,
    ) -> Element<'text, Message> {
        use crate::domains::ui::views::components::primitives::{
            ControlRole, ControlState, ControlStyle, text_action,
        };
        let sizes = &self.root.domains.ui.state.size_provider;
        let role = if primary {
            ControlRole::Primary
        } else {
            ControlRole::Secondary
        };
        let action_id = super::action_id(&message);
        let event = message.clone();
        let message = enabled.then_some(message);
        if !self.root.interface_mode.is_tenfoot() {
            return text_action(sizes, title, action_id, message, role);
        }
        // The control gives its word the color.
        let label = self
            .label(title, 15.0)
            .font(role.font())
            .color_maybe(None::<Color>);
        let control = button(label)
            .padding([self.scale(9.0), self.scale(13.0)])
            .on_press_maybe(message)
            .style(
                ControlStyle::couch(sizes)
                    .button(role, ControlState::default()),
            );
        if enabled && primary {
            // The accent does not stand out from copper.
            couch_action_with_ring(
                control,
                event,
                self.scale(1.0),
                action_id,
                self.palette.background,
            )
        } else if enabled {
            keyboard_action_with_id(control, event, self.scale(1.0), action_id)
        } else {
            control.into()
        }
    }
    /// Desktop actions keep their full names as hover and keyboard hints.
    /// Shared TV pages keep words and the larger remote focus target.
    pub fn tool(
        self,
        name: &'static str,
        sign: Icon,
        message: Message,
        enabled: bool,
    ) -> Element<'a, Message> {
        if self.root.interface_mode.is_tenfoot() {
            return self.helper(sign, name, message, enabled);
        }
        let kit = self.root.domains.ui.state.size_provider.kit();
        action(&kit, name)
            .only_icon(sign)
            .quiet()
            .id(super::action_id(&message))
            .on_press_maybe(enabled.then_some(message))
            .into()
    }

    /// A command that helps beside what the page shows, or stands in every row
    /// of a list. It has no ground.
    pub fn helper<'text>(
        self,
        sign: Icon,
        title: impl text::IntoFragment<'text>,
        message: Message,
        enabled: bool,
    ) -> Element<'text, Message> {
        let sizes = &self.root.domains.ui.state.size_provider;
        let id = super::action_id(&message);
        let event = enabled.then(|| message.clone());
        if self.root.interface_mode.is_tenfoot() {
            let control = couch_helper(sizes, sign, title, self.reading(15.0))
                .padding([self.scale(9.0), self.scale(11.0)])
                .on_press_maybe(event);
            return if enabled {
                keyboard_action_with_id(control, message, sizes.scale, id)
            } else {
                control.into()
            };
        }
        action(&sizes.kit(), title)
            .bare()
            .icon(sign)
            .id(id)
            .on_press_maybe(event)
            .into()
    }
    pub fn choice<'text>(
        self,
        title: impl text::IntoFragment<'text>,
        selected: bool,
        message: Message,
        enabled: bool,
    ) -> Element<'text, Message> {
        let title = self.label(title, 15.0);
        let content: Element<'text, Message> = if selected && self.tv_editor() {
            row![
                title.width(Length::Fill),
                self.label("Selected", 14.).color(self.palette.accent)
            ]
            .align_y(iced::Alignment::Center)
            .spacing(self.scale(8.))
            .into()
        } else {
            title.into()
        };
        self.choice_content(content, selected, message, enabled)
    }
    pub(super) fn choice_content<'text>(
        self,
        content: Element<'text, Message>,
        selected: bool,
        message: Message,
        enabled: bool,
    ) -> Element<'text, Message> {
        let p = self.palette;
        let event = message.clone();
        let action_id = super::action_id(&event);
        let control = button(content)
            .padding(self.scale(12.0))
            .width(Length::Fill)
            .on_press_maybe(enabled.then_some(message))
            .style(move |_: &Theme, status| button::Style {
                background: Some(
                    if selected || status == button::Status::Hovered {
                        p.raised
                    } else {
                        p.panel
                    }
                    .into(),
                ),
                text_color: if status == button::Status::Disabled {
                    Color { a: 0.45, ..p.muted }
                } else {
                    p.ink
                },
                border: Border {
                    color: if selected { p.accent } else { p.line },
                    width: if selected { 2.0 } else { 1.0 },
                    ..Default::default()
                },
                ..Default::default()
            });
        if enabled && self.tv_editor() {
            // The one that is chosen has a frame in the accent already.
            couch_action_with_ring(
                control,
                event,
                self.scale(1.0),
                action_id,
                p.ink,
            )
        } else if enabled {
            keyboard_action_with_id(control, event, self.scale(1.0), action_id)
        } else {
            control.into()
        }
    }
    /// One of several views of the same thing, of which one is shown.
    pub fn tab<'text>(
        self,
        title: impl text::IntoFragment<'text>,
        shown: bool,
        message: Message,
    ) -> Element<'text, Message> {
        use crate::domains::ui::views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        };
        let action_id = super::action_id(&message);
        let sizes = &self.root.domains.ui.state.size_provider;
        // The one that is shown has no sign, which would make it wider and
        // move the next one away from the pointer.
        let tab =
            button(self.label(title, 15.).font(ControlRole::Quiet.font()))
                .padding([self.scale(8.), self.scale(12.)])
                .on_press(message.clone())
                .style(ControlStyle::desktop(sizes).button(
                    ControlRole::Quiet,
                    ControlState {
                        selected: shown,
                        ..Default::default()
                    },
                ));
        keyboard_action_with_id(tab, message, self.scale(1.), action_id)
    }
    /// Resolve display context from the current authorized catalogue only.
    /// Canonical episode numbers and the server's episode title stay intact
    /// when either reference is absent; source labels never name an episode.
    pub fn item_subtitle(self, item: &ItemView) -> Option<String> {
        self.media_subtitle(item.media_id, item.subtitle.as_deref())
    }
    pub fn turn_caption(
        self,
        turn: &super::model::TurnView,
        item: &ItemView,
    ) -> String {
        let progress = progress_label(turn.progress);
        let source = turn.source_title.trim();
        if self.item_subtitle(item).is_some_and(|label| {
            label.trim().strip_prefix(source).is_some_and(|tail| {
                tail.is_empty() || tail.trim_start().starts_with('·')
            })
        }) {
            progress.to_owned()
        } else {
            format!("{}  ·  {progress}", turn.source_title)
        }
    }
    pub fn media_subtitle(
        self,
        media: MediaID,
        numbers: Option<&str>,
    ) -> Option<String> {
        let series_title = self.episode_series_title(media);
        match (series_title, numbers) {
            (Some(series), Some(numbers)) => {
                Some(format!("{series} · {numbers}"))
            }
            (Some(series), None) => Some(series),
            (None, subtitle) => subtitle.map(str::to_owned),
        }
    }
    /// The channel API supplies the order and titles. Only enrich a row
    /// with an unambiguous local record under the current library grant.
    fn qualified(
        self,
        media: MediaID,
        library: Option<ferrex_model::LibraryId>,
    ) -> Option<ferrex_player_repository::QualifiedMediaRecord> {
        let grant = self.root.content_access.as_ref()?;
        let channels = &self.root.domains.ui.state.channels;
        if !channels.personal_content.as_ref().is_some_and(|scope| {
            scope.account_id == grant.account_id
                && scope.server_url == self.root.server_url
                && scope.is_current(self.root)
        }) {
            return None;
        }
        self.root
            .domains
            .ui
            .state
            .repo_accessor
            .qualified_media(
                grant,
                None,
                &[QualifiedMediaQuery {
                    media_id: media,
                    expected_library: library,
                }],
            )
            .ok()?
            .records
            .pop()?
    }

    pub fn media_library(
        self,
        media: MediaID,
    ) -> Option<ferrex_model::LibraryId> {
        self.qualified(media, None)
            .map(|record| record.key.library_id)
    }

    pub fn selected_series_title(self, media: MediaID) -> Option<String> {
        let QualifiedMedia::Series(series) = self.qualified(media, None)?.media
        else {
            return None;
        };
        let title = series.get().title.to_string();
        (!title.trim().is_empty()).then_some(title)
    }

    pub(crate) fn programme_poster(
        self,
        media: MediaID,
        identity: String,
        width: f32,
    ) -> (Element<'a, crate::domains::ui::messages::UiMessage>, String) {
        use crate::common::ui_utils::Icon;
        let mut label = match media {
            MediaID::Movie(_) => "Movie",
            MediaID::Episode(_) => "Episode",
            MediaID::Series(_) => "Series",
            _ => "Media",
        }
        .to_owned();
        let record = self.qualified(media, None).and_then(|row| {
            if let QualifiedMedia::Episode(episode) = &row.media {
                let e = episode.get();
                label = format!(
                    "S{:02} E{:02}",
                    e.details.season_number, e.details.episode_number
                );
                self.qualified(
                    MediaID::Series(SeriesID(e.series_id.0)),
                    Some(row.key.library_id),
                )
            } else {
                Some(row)
            }
        });
        let art_media = record.as_ref().map_or(media, |row| row.key.media_id);
        let iid = record.and_then(|row| match row.media {
            QualifiedMedia::Movie(movie) => {
                match movie.get().details.primary_poster_iid {
                    ArchivedOption::Some(id) => Some(id),
                    _ => None,
                }
            }
            QualifiedMedia::Series(series) => {
                match series.get().details.primary_poster_iid {
                    ArchivedOption::Some(id) => Some(id),
                    _ => None,
                }
            }
            _ => None,
        });
        let art = image_for(*art_media.as_uuid())
            .iid(iid)
            .skip_request(iid.is_none())
            .placeholder(if matches!(media, MediaID::Movie(_)) {
                Icon::Film
            } else {
                Icon::Tv
            })
            .context_menu(false)
            .hover_scale_enabled(false)
            .request_size(ImageSize::Poster(
                self.root.domains.settings.display.library_poster_quality,
            ))
            .display_size(self.scale(width), self.scale(width * 1.5))
            .tight_bounds()
            .item_identity(identity)
            .priority(ferrex_core::player_prelude::Priority::Visible);
        (art.artwork(!self.root.interface_mode.is_tenfoot()), label)
    }

    fn episode_series_title(self, media: MediaID) -> Option<String> {
        if !matches!(media, MediaID::Episode(_)) {
            return None;
        }
        let authority = self.root.content_access.as_ref()?;
        let personal = self
            .root
            .domains
            .ui
            .state
            .channels
            .personal
            .authority
            .as_ref()?;
        if authority.account_id != personal.account_id
            || personal.server != self.root.server_url
        {
            return None;
        }
        let accessor = &self.root.domains.ui.state.repo_accessor;
        let episode = accessor
            .qualified_media(
                authority,
                None,
                &[QualifiedMediaQuery {
                    media_id: media,
                    expected_library: None,
                }],
            )
            .ok()?
            .records
            .pop()??;
        let QualifiedMedia::Episode(reference) = episode.media else {
            return None;
        };
        let series = accessor
            .qualified_media(
                authority,
                None,
                &[QualifiedMediaQuery {
                    media_id: MediaID::Series(SeriesID(
                        reference.get().series_id.0,
                    )),
                    expected_library: Some(episode.key.library_id),
                }],
            )
            .ok()?
            .records
            .pop()??;
        let QualifiedMedia::Series(series) = series.media else {
            return None;
        };
        let title = series.get().title.to_string();
        (!title.trim().is_empty()).then_some(title)
    }
    pub fn artwork(
        self,
        media: MediaID,
        identity: String,
        width: f32,
    ) -> Element<'a, Message> {
        self.programme_poster(media, identity, width)
            .0
            .map(|_| Message::Noop)
    }
}

pub fn duration(ms: Option<u64>) -> String {
    ms.map(|v| format!("{} min", v.div_ceil(60_000)))
        .unwrap_or_else(|| "Duration unknown".into())
}
pub(crate) fn order_fact(order: SourceOrder) -> Fact {
    let sign = match order {
        SourceOrder::Ordered => Icon::ListOrdered,
        SourceOrder::ShuffledRounds => Icon::Shuffle,
    };
    fact(sign, order_label(order))
}

pub(crate) fn turn_fact(size: TurnSize) -> Fact {
    let sign = match size {
        TurnSize::ApproximateTime(_) => Icon::Clock,
        _ => Icon::ListVideo,
    };
    fact(sign, turn_label(size))
}

pub(crate) fn progress_fact(progress: Progress) -> Fact {
    let sign = match progress {
        Progress::Ordinary => Icon::Library,
        Progress::Independent => Icon::History,
    };
    fact(sign, progress_label(progress))
}

pub(crate) fn caught_up_fact(behavior: CaughtUp) -> Fact {
    match behavior {
        CaughtUp::Repeat => fact(Icon::Repeat, "Repeat when caught up"),
        CaughtUp::Wait => fact(Icon::Hourglass, "Wait for new releases"),
    }
}

pub fn progress_label(progress: Progress) -> &'static str {
    match progress {
        Progress::Ordinary => "Library progress",
        Progress::Independent => "Separate channel progress",
    }
}
pub fn order_label(order: SourceOrder) -> &'static str {
    match order {
        SourceOrder::Ordered => "Follow source order",
        SourceOrder::ShuffledRounds => "Shuffle each round",
    }
}
pub fn turn_label(size: TurnSize) -> String {
    match size {
        TurnSize::OneItem => "One episode or movie".into(),
        TurnSize::EpisodeCount(1) => "One episode per turn".into(),
        TurnSize::EpisodeCount(n) => format!("{n} episodes per turn"),
        TurnSize::ApproximateTime(60_000) => "About one minute per turn".into(),
        TurnSize::ApproximateTime(ms) if ms.is_multiple_of(60_000) => {
            format!("About {} minutes per turn", ms / 60_000)
        }
        TurnSize::ApproximateTime(ms) => {
            let mut time = super::directory::clock(ms);
            if !ms.is_multiple_of(1_000) {
                time.push_str(&format!(".{:03}", ms % 1000));
            }
            format!("About {time} per turn")
        }
    }
}
#[cfg(test)]
#[test]
fn compact_turn_labels_preserve_partial_minutes() {
    assert_eq!(
        turn_label(TurnSize::ApproximateTime(45_000)),
        "About 0:45 per turn"
    );
    assert_eq!(
        turn_label(TurnSize::ApproximateTime(3_601_007)),
        "About 1:00:01.007 per turn"
    );
    assert_eq!(
        turn_label(TurnSize::ApproximateTime(60_000)),
        "About one minute per turn"
    );
}

pub fn header<'a>(
    c: Context<'a>,
    title: impl text::IntoFragment<'a>,
    back: bool,
) -> Element<'a, Message> {
    let heading = c.label(title, 28.0);
    let back =
        back.then(|| c.tool("Back", Icon::ArrowLeft, Message::Back, true));
    let content = if c.root.interface_mode.is_tenfoot() {
        row![heading].push(back)
    } else {
        row![].push(back).push(heading)
    };
    content
        .spacing(c.scale(12.))
        .align_y(iced::Alignment::Center)
        .wrap()
        .into()
}
pub fn errors<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let mut content = column![].spacing(c.scale(8.0));
    if let Some(error) = &state.error {
        content = content.push(
            row![
                c.label(error, 15.0),
                c.helper(Icon::RefreshCw, "Reload", Message::Refresh, true)
            ]
            .spacing(12)
            .align_y(iced::Alignment::Center),
        );
    }
    for (id, attempt) in &state.writes {
        let relevant = match &attempt.payload {
            super::WritePayload::Save { draft, .. } => {
                state.draft.as_ref().is_some_and(|d| d.id == draft.id)
            }
            super::WritePayload::Manual { .. } => {
                matches!(state.presentation.route, Route::WatchRecord(id) if state.manual_attempt_matches(attempt, id))
            }
            super::WritePayload::Follow { .. } => false,
        };
        if !relevant || attempt.phase == WritePhase::Committed {
            continue;
        }
        if attempt.phase == WritePhase::Rejected
            && matches!(&attempt.payload, super::WritePayload::Save { draft, .. }
                if state.definition_review.as_ref().is_some_and(|review| review.draft_id == draft.id))
        {
            content = content.push(c.muted(
                "Saved settings changed. Review them before saving again.",
                15.0,
            ));
            continue;
        }
        let status: Element<'a, Message> = match attempt.phase {
            WritePhase::Pending => c.muted("Saving…", 15.0).into(),
            _ => row![
                c.label(if attempt.was_uncertain { "This action isn’t confirmed. Retry uses the same request." }
                    else { "Couldn’t complete this action." }, 15.0),
                c.action("Retry", Message::RetryWrite(*id), true, true),
            ].spacing(12).align_y(iced::Alignment::Center).into(),
        };
        content = content.push(status);
    }
    content.into()
}

/// Native consumers can use these labels after the focused control proposal is
/// approved. They do not derive settings or activity from absent support.
pub fn selection_label(
    value: &ferrex_player_api::channels::IndependentSeriesSelectionV1,
) -> String {
    use ferrex_player_api::channels::IndependentSeriesSelectionV1;
    match value {
        IndependentSeriesSelectionV1::All => "All episodes".into(),
        IndependentSeriesSelectionV1::Only { windows }
            if windows.is_empty() =>
        {
            "No episodes selected".into()
        }
        IndependentSeriesSelectionV1::Only { windows } => windows
            .iter()
            .map(|window| match (window.first_episode, window.last_episode) {
                (Some(first), Some(last)) if first == last => {
                    format!("S{:02} · E{first:02}", window.season_number)
                }
                (Some(first), Some(last)) => format!(
                    "S{:02} · E{first:02}–E{last:02}",
                    window.season_number
                ),
                _ => format!("Season {}", window.season_number),
            })
            .collect::<Vec<_>>()
            .join(" · "),
    }
}
pub fn activity_label(
    item: &ferrex_player_api::channels::ChannelActivityItemV1,
) -> &'static str {
    match item.kind {
        ferrex_player_api::channels::ChannelActivityKindV1::Played => "Played",
        ferrex_player_api::channels::ChannelActivityKindV1::Skipped => {
            "Skipped"
        }
    }
}
pub fn activity_subtitle(
    root: &State,
    item: &ferrex_player_api::channels::ChannelActivityItemV1,
) -> Option<String> {
    item.item
        .as_ref()
        .and_then(|item| super::home::item_subtitle(root, item))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::ui::channels::{ChannelsMessage, lineup::control},
        state::InterfaceMode,
    };
    use iced::{
        Event, Pixels, Size,
        advanced::{
            clipboard,
            layout::Limits,
            renderer::{Headless, Style},
            widget::{Id, Tree, operation::focusable},
        },
        mouse, window,
    };
    use iced_runtime::{UserInterface, user_interface::Cache};
    use std::time::Instant;

    /// The first pixels from the left edge of an action inwards, while the
    /// remote control is on it.
    fn edge<M>(
        renderer: &mut iced::Renderer,
        action: Element<'_, M>,
        id: Id,
    ) -> Vec<[u8; 3]> {
        let size = Size::new(400.0, 80.0);
        let cursor = mouse::Cursor::Unavailable;
        let mut ui =
            UserInterface::build(action, size, Cache::default(), renderer);
        ui.operate(renderer, &mut focusable::focus::<()>(id));
        ui.update(
            &[Event::Window(
                window::Event::RedrawRequested(Instant::now()),
            )],
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut Vec::new(),
        );
        let style = Style {
            text_color: Color::WHITE,
        };
        ui.draw(renderer, &Theme::Dark, &style, cursor);
        let pixels = <iced::Renderer as Headless>::screenshot(
            renderer,
            Size::new(400, 80),
            1.0,
            Color::BLACK,
        );
        // Below the upper edge, and before the word begins.
        let row = 10 * 400 * 4;
        pixels[row..row + 8 * 4]
            .chunks_exact(4)
            .map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect()
    }

    fn width(edge: &[[u8; 3]], color: Color) -> usize {
        let [red, green, blue, _] = color.into_rgba8();
        edge.iter()
            .filter(|pixel| {
                pixel
                    .iter()
                    .zip([red, green, blue])
                    .all(|(drawn, wanted)| drawn.abs_diff(wanted) <= 3)
            })
            .count()
    }

    fn height<'a, M>(
        renderer: &iced::Renderer,
        control: impl Into<Element<'a, M>>,
    ) -> f32 {
        let mut control = control.into();
        let mut tree = Tree::new(&control);
        let limits = Limits::new(Size::ZERO, Size::new(800.0, 800.0));
        let control = control.as_widget_mut();
        control.layout(&mut tree, renderer, &limits).size().height
    }

    /// Of a row whose controls are not equally high, one has its middle below
    /// that of the others. Down leads there instead of to the next row.
    #[tokio::test]
    async fn what_only_helps_is_as_high_as_the_buttons_beside_it() {
        use crate::{
            domains::ui::views::components::primitives::couch_button,
            infra::design_tokens::{ScalingContext, SizeProvider},
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = InterfaceMode::TenFoot;
        state.domains.ui.state.channels.personal.presentation.route =
            Route::TurnSettings(DraftId(uuid::Uuid::nil()));
        let renderer = <iced::Renderer as Headless>::new(
            Font::with_name("Inter"),
            Pixels(16.0),
            None,
        )
        .await
        .unwrap();
        // Letters have whole sizes at every scale, margins do not.
        for scale in [0.667, 0.711, 1.0, 1.333] {
            let scaling = ScalingContext::new().with_user_scale(scale);
            state.domains.ui.state.size_provider = SizeProvider::new(scaling);
            let c = Context::new(&state);
            let sizes = &state.domains.ui.state.size_provider;

            let save = c.action("Save", Message::Save, true, false);
            let sign = Icon::RefreshCw;
            let reload = c.helper(sign, "Reload", Message::Refresh, true);
            assert_eq!(height(&renderer, reload), height(&renderer, save));

            let save = control(c, "Save", ChannelsMessage::Save, true, false);
            let refresh = ChannelsMessage::Refresh;
            let refresh = control(c, "Refresh", refresh, true, false);
            assert_eq!(height(&renderer, refresh), height(&renderer, save));

            let save = Some(Message::Save);
            let save = couch_button(sizes, "Save", save, false);
            let reload = couch_helper(sizes, sign, "Reload", 24.0)
                .on_press(Message::Refresh);
            assert_eq!(height(&renderer, reload), height(&renderer, save));
        }
    }

    /// From the couch a line of one pixel is not enough, and neither is a
    /// line in the color of what it lies on.
    #[tokio::test]
    async fn the_remote_control_is_seen_on_filled_and_on_chosen_actions() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = InterfaceMode::TenFoot;
        state.domains.ui.state.channels.personal.presentation.route =
            Route::TurnSettings(DraftId(uuid::Uuid::nil()));
        let c = Context::new(&state);
        assert!(c.tv_editor());
        let mut renderer = <iced::Renderer as Headless>::new(
            Font::with_name("Inter"),
            Pixels(16.0),
            None,
        )
        .await
        .unwrap();
        let renderer = &mut renderer;
        let id = super::super::action_id;

        let leading = c.action("Save changes", Message::Save, true, true);
        let drawn = edge(renderer, leading, id(&Message::Save));
        assert!(width(&drawn, c.palette.background) >= 2, "{drawn:?}");

        for chosen in [false, true] {
            let choice = c.choice("In order", chosen, Message::Save, true);
            let drawn = edge(renderer, choice, id(&Message::Save));
            assert!(width(&drawn, c.palette.ink) >= 2, "{drawn:?}");
        }

        let save = ChannelsMessage::Save;
        let drawn = edge(
            renderer,
            control(c, "Save", save, true, true),
            Id::new("lineup:Save"),
        );
        assert!(width(&drawn, c.palette.background) >= 2, "{drawn:?}");
        let chosen = ChannelsMessage::Manual(true);
        let drawn = edge(
            renderer,
            control(c, "Choose titles", chosen, true, true),
            Id::new("lineup:Choose titles"),
        );
        assert!(width(&drawn, c.palette.ink) >= 2, "{drawn:?}");
    }
}
