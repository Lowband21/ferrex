use super::super::authoring::personal::PresentationContext as Context;
use super::*;
use crate::common::ui_utils::icon_text_with_size;
use crate::domains::ui::theme;
use crate::domains::ui::widgets::keyboard_action::couch_action_with_ring;
use ferrex_player_kit::{Icon, Ink, Type, word};
mod cover;
mod editor;
mod guide;
mod recorder;
mod shelf;
use chrono::{DateTime, Local};
use editor::editor;
pub(crate) use guide::{Grid, grid};
use guide::{guide, station_page};
use iced::widget::progress_bar;
use iced::{
    Alignment, Border, Element, Length,
    widget::{
        Id, button, column, container, responsive, row, scrollable, text_input,
    },
};
use playback::Action;
use recorder::{recording, recordings, rules};

type Face<'a> = Element<'a, UiMessage>;

impl Live {
    pub(crate) fn scene(&self) -> String {
        format!(
            "broadcast:{}:{:?}:{}:{}:{}:{}:{}:{:?}:{:?}",
            self.visit,
            self.page,
            self.search.is_some(),
            self.draft.is_some(),
            self.confirmation.is_some() || self.discarding,
            self.list_offset + self.offset,
            self.guide.is_some(),
            self.start,
            self.focus_station
        )
    }
    pub(crate) fn preferred(&self) -> Id {
        key(if self.search.is_some() {
            "key-0-0"
        } else if self.discarding || self.confirmation.is_some() {
            "back"
        } else if self.draft.is_some() {
            "save"
        } else {
            match self.page {
                Page::Guide => {
                    if let Some(listing) = self.first_listing() {
                        return key(listing.to_string());
                    }
                    if let Some(ch) = self.first_station() {
                        return key(format!("watch-{}", ch.id));
                    }
                    "find"
                }
                Page::Library(Filter::Saved) => {
                    if let Some(r) = self.recorder.as_ref()
                        && let Some(id) = shelf::first(self, r)
                    {
                        return key(id.to_string());
                    }
                    "recordings"
                }
                Page::Library(_) => "recordings",
                Page::Rules => "rules",
                Page::Station(_) => "watch",
                Page::Programme(ch, p) => guide::primary(self, ch, p),
                Page::Recording(id) => {
                    let row = self
                        .recorder
                        .as_ref()
                        .and_then(|r| r.recordings.iter().find(|j| j.id == id));
                    if let Some(j) = row
                        && let Some((_, other)) =
                            recorder::alternatives(self, j).first()
                    {
                        return key(format!("instead-{}", other.id));
                    }
                    match row {
                        Some(j)
                            if j.status == Status::Deleted
                                && !self.read_only() =>
                        {
                            "restore"
                        }
                        Some(j)
                            if j.media.is_some()
                                || matches!(
                                    j.status,
                                    Status::Recording | Status::Finalizing
                                ) =>
                        {
                            "watch"
                        }
                        Some(j)
                            if !self.read_only()
                                && self.recorder.as_ref().is_some_and(
                                    |r| {
                                        r.rules
                                            .iter()
                                            .any(|rule| rule.id == j.rule)
                                    },
                                ) =>
                        {
                            "edit"
                        }
                        _ => "back",
                    }
                }
            }
        })
    }
}

fn key(id: impl AsRef<str>) -> Id {
    Id::from(format!("live-{}", id.as_ref()))
}
fn size(c: Context<'_>, n: f32) -> f32 {
    if c.root.interface_mode.is_tenfoot() {
        n * 1.35
    } else {
        n
    }
}
fn gap(c: Context<'_>) -> f32 {
    c.scale(if c.root.interface_mode.is_tenfoot() {
        14.
    } else {
        9.
    })
}
fn card<'a>(
    c: Context<'a>,
    id: impl AsRef<str>,
    content: impl Into<Face<'a>>,
    message: Message,
    selected: bool,
    width: Length,
) -> Face<'a> {
    let p = c.palette;
    let id = key(id);
    let dispatch = ui(message);
    let control = button(content)
        .padding([gap(c), gap(c) * 1.4])
        .on_press(dispatch.clone())
        .width(width)
        .style(move |_, status| {
            let hit = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: Some(
                    if selected {
                        p.accent.scale_alpha(0.20)
                    } else if hit {
                        p.raised
                    } else {
                        p.panel
                    }
                    .into(),
                ),
                border: Border {
                    radius: Default::default(),
                    width: if selected { 2. } else { 1. },
                    color: if selected {
                        p.accent
                    } else if hit {
                        p.muted
                    } else {
                        p.line
                    },
                },
                text_color: p.ink,
                ..Default::default()
            }
        });
    let body = container(control).width(width).id(id.clone());
    couch_action_with_ring(body, dispatch, c.scale(1.), id, p.ink)
}

pub(crate) fn controls(state: &State) -> ferrex_player_kit::Kit {
    let sizes = &state.domains.ui.state.size_provider;
    if state.interface_mode.is_tenfoot() {
        ferrex_player_kit::Kit::new(sizes.scale(1.44))
    } else {
        sizes.kit()
    }
}

fn action<'a>(
    c: Context<'a>,
    id: impl AsRef<str>,
    label: impl Into<String>,
    m: Message,
    selected: bool,
) -> Face<'a> {
    let id = key(id);
    let toggle = matches!(
        m,
        Message::Adjust(_)
            | Message::Category(_)
            | Message::Send(
                Command::Preference { .. } | Command::Protect { .. }
            )
    );
    let mut button = ferrex_player_kit::action(&controls(c.root), label.into());
    button = match &m {
        Message::Confirm(
            _,
            Command::Delete { .. }
            | Command::CancelRule { .. }
            | Command::Cancel { .. },
        )
        | Message::Send(
            Command::Delete { .. }
            | Command::CancelRule { .. }
            | Command::Cancel { .. },
        )
        | Message::Discard => button.danger(),
        _ if toggle && selected => button.on(true).icon(Icon::Check),
        _ if selected => button.lead(),
        _ => button,
    };
    button = match &m {
        Message::Player(_) => button.icon(Icon::Play),
        Message::New(.., Plan::Once | Plan::Now) => {
            button.icon(Icon::CircleDot)
        }
        Message::New(.., Plan::Series) => button.icon(Icon::Layers),
        Message::New(.., Plan::Timer | Plan::TimerAt(_)) => {
            button.icon(Icon::Clock)
        }
        Message::Save => button.icon(Icon::Check),
        Message::Options => button.icon(if live(c.root).expanded {
            Icon::ChevronUp
        } else {
            Icon::ChevronDown
        }),
        _ => button,
    };
    let dispatch = ui(m);
    let body = container(button.on_press(dispatch.clone())).id(id.clone());
    couch_action_with_ring(body, dispatch, c.scale(1.), id, c.palette.ink)
}
fn play<'a>(c: Context<'a>, id: &str, label: &str, a: Action) -> Face<'a> {
    if live(c.root).tuning.is_some() {
        return c.muted("Tuning…", size(c, 16.)).into();
    }
    action(c, id, label, playback::message(a), true)
}
fn panel<'a>(c: Context<'a>, body: impl Into<Face<'a>>) -> Face<'a> {
    container(body)
        .padding(gap(c) * 1.7)
        .width(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.panel))
        .into()
}
fn stamp(seconds: i64, format: &str) -> String {
    let Some(date) = DateTime::from_timestamp(seconds, 0) else {
        return String::new();
    };
    let local = date.with_timezone(&Local);
    let mut text = local.format(format).to_string();
    if format.contains("%H:%M") && timer::alternate(seconds).is_some() {
        text.push_str(&local.format(" %:z").to_string());
    }
    text
}
pub(super) fn when(seconds: i64) -> String {
    stamp(seconds, "%a %-d %b  %H:%M")
}
pub(super) fn time(seconds: i64) -> String {
    stamp(seconds, "%H:%M")
}
pub(super) fn ending(start: i64, end: i64) -> String {
    if stamp(start, "%F") != stamp(end, "%F") {
        when(end)
    } else {
        time(end)
    }
}
pub(super) fn ending_label(start: i64, end: i64, inferred: bool) -> String {
    let mut label = ending(start, end);
    if inferred {
        label.push_str(" (estimated)");
    }
    label
}
fn times(p: &Programme) -> String {
    format!(
        "{} – {}",
        when(p.start),
        ending_label(p.start, p.end, p.end_inferred)
    )
}
pub(super) fn shorten(t: &str, n: usize) -> String {
    if t.chars().count() > n {
        format!(
            "{}…",
            t.chars().take(n.saturating_sub(1)).collect::<String>()
        )
    } else {
        t.into()
    }
}
fn station(s: &Station) -> String {
    format!(
        "{}{}{}",
        if s.favourite { "★  " } else { "" },
        if s.number.is_empty() {
            String::new()
        } else {
            format!("{}  ", s.number)
        },
        s.name
    )
}
fn programme(p: &Programme) -> String {
    title_with_episode(&p.title, p.season, p.episode, p.subtitle.as_deref())
}

pub(super) fn airing(p: &AirTime) -> String {
    title_with_episode(&p.title, p.season, p.episode, p.subtitle.as_deref())
}

fn title_with_episode(
    title: &str,
    season: Option<u16>,
    episode: Option<u16>,
    subtitle: Option<&str>,
) -> String {
    let mut s = title.to_owned();
    if let (Some(season), Some(episode)) = (season, episode) {
        s.push_str(&format!("  ·  S{season} E{episode}"));
    }
    if let Some(sub) = subtitle
        && !sub.is_empty()
        && sub != title
    {
        s.push_str("  ·  ");
        s.push_str(sub);
    }
    s
}

impl Live {
    pub(in crate::domains::ui::channels) fn shortcuts(
        &self,
    ) -> impl Iterator<Item = (&'static str, &'static str, Icon, Page)> {
        [
            ("open", "Live TV", Icon::Radio, Page::Guide),
            (
                "library",
                "Recordings",
                Icon::CircleDot,
                Page::Library(Filter::Saved),
            ),
        ]
        .into_iter()
        .filter(|(_, _, _, page)| self.permits(*page))
    }
}

pub(crate) fn entry(c: Context<'_>) -> Option<Face<'_>> {
    let s = live(c.root);
    if s.access == GuideAccess::None {
        return None;
    }
    let mut links = row![].spacing(gap(c));
    for (id, title, _, page) in s.shortcuts() {
        links = links.push(action(c, id, title, Message::Open(page), false));
    }
    Some(links.wrap().into())
}

pub(crate) fn view(root: &State) -> Face<'_> {
    responsive(move |bounds| body(Context::new(root).measured(bounds))).into()
}

fn tool<'a>(
    c: Context<'a>,
    id: &str,
    sign: Icon,
    title: &str,
    m: Message,
    active: bool,
) -> Face<'a> {
    let p = c.palette;
    let compact = c.bounds.width
        < c.scale(if c.root.interface_mode.is_tenfoot() {
            990.
        } else {
            726.
        });
    let icon = icon_text_with_size(sign, c.scale(size(c, 17.)))
        .color(if active { p.accent } else { p.muted });
    let mut contents = row![].align_y(Alignment::Center).spacing(gap(c) * 0.75);
    let only_icon = compact && matches!(id, "refresh" | "back");
    if !compact || only_icon {
        contents = contents.push(icon);
    }
    if !only_icon {
        contents = contents.push(
            c.label(title.to_owned(), size(c, 16.)).color(if active {
                p.accent
            } else {
                p.ink
            }),
        );
    }
    let id = key(id);
    let message = ui(m);
    let view = button(contents)
        .padding([gap(c), gap(c) * if compact { 0.92 } else { 1.4 }])
        .on_press(message.clone())
        .style(move |_, status| {
            let hovered = matches!(
                status,
                button::Status::Pressed | button::Status::Hovered
            );
            button::Style {
                background: if hovered {
                    Some(p.raised.into())
                } else if active {
                    Some(p.accent.scale_alpha(0.13).into())
                } else {
                    None
                },
                border: Border {
                    radius: Default::default(),
                    ..Default::default()
                },
                text_color: p.ink,
                ..Default::default()
            }
        });
    couch_action_with_ring(
        container(view).id(id.clone()),
        message,
        c.scale(1.),
        id,
        p.ink,
    )
}

fn navigation<'a>(c: Context<'a>, s: &'a Live, modal: bool) -> Face<'a> {
    let home = !modal && matches!(s.page, Page::Guide | Page::Library(_));
    let spread = !modal
        && c.bounds.width
            > c.scale(if c.root.interface_mode.is_tenfoot() {
                1220.
            } else {
                860.
            });
    let back = if modal {
        action(
            c,
            "back",
            if s.discarding {
                "Keep editing"
            } else if s.confirmation.is_some() {
                "Go back"
            } else {
                "Back"
            },
            Message::Back,
            false,
        )
    } else {
        tool(
            c,
            "back",
            Icon::ArrowLeft,
            if home { "Your channels" } else { "Back" },
            Message::Back,
            false,
        )
    };
    let mut top = row![back].align_y(Alignment::Center).spacing(gap(c) * 0.5);
    if !modal {
        if s.permits(Page::Guide) {
            top = top.push(tool(
                c,
                "guide",
                Icon::Radio,
                "Live TV",
                Message::Go(Page::Guide),
                matches!(
                    s.page,
                    Page::Guide | Page::Programme(..) | Page::Station(_)
                ),
            ));
        }
        top = top
            .push(tool(
                c,
                "recordings",
                Icon::CircleDot,
                "Recordings",
                Message::Go(Page::Library(s.filter)),
                matches!(s.page, Page::Library(_) | Page::Recording(_)),
            ))
            .push(tool(
                c,
                "rules",
                Icon::Calendar,
                "Rules",
                Message::Go(Page::Rules),
                s.page == Page::Rules,
            ));
        if spread {
            top = top.push(iced::widget::Space::new().width(Length::Fill));
        }
        top = top.push(tool(
            c,
            "refresh",
            Icon::RefreshCw,
            if s.show_loading() {
                "Refreshing…"
            } else {
                "Refresh"
            },
            Message::Refresh,
            s.show_loading(),
        ));
    }
    // A wrapping row lays out a fill-width spacer as a whole row.
    let top: Face<'a> = if spread {
        top.width(Length::Fill).into()
    } else {
        top.wrap().into()
    };
    container(top)
        .padding(c.scale(3.))
        .width(Length::Fill)
        .style(move |_| c.palette.panel(c.palette.panel))
        .into()
}

fn body<'a>(c: Context<'a>) -> Face<'a> {
    let s = live(c.root);
    let mut body = column![].spacing(gap(c) * 1.5);
    let modal =
        s.confirmation.is_some() || s.search.is_some() || s.draft.is_some();
    let top = navigation(c, s, modal);
    let guide_page = !modal && s.page == Page::Guide;
    let pinned = guide_page && guide::pin_header(c, s);
    let pinned_draft = s.draft.as_ref().filter(|_| {
        !s.discarding
            && s.search.is_none()
            && s.confirmation.is_none()
            && c.bounds.height > c.scale(size(c, 495.))
            && c.bounds.width >= c.scale(size(c, 655.))
    });
    if guide_page && !pinned {
        body = body.push(guide::header(c, s));
    }
    if s.read_only() && !modal {
        body = body.push(c.muted(
            "Viewing only · Sign in with full access to make changes.",
            size(c, 16.),
        ));
    }
    if s.discarding {
        let title = if s.uncertain.is_some() {
            "Leave without checking whether it was saved?"
        } else {
            "Discard your changes?"
        };
        body = body
            .push(c.label(title, size(c, 24.)))
            .push(
                c.muted(
                    s.draft
                        .as_ref()
                        .map(|d| d.title.as_str())
                        .unwrap_or_default(),
                    size(c, 17.),
                ),
            )
            .push(action(
                c,
                "discard",
                if s.uncertain.is_some() {
                    "Leave editor"
                } else {
                    "Discard changes"
                },
                Message::Discard,
                false,
            ));
    } else if let Some((text, command)) = &s.confirmation {
        body = body.push(c.label(text.as_str(), size(c, 23.))).push(action(
            c,
            "confirm",
            match command {
                Command::Retain { .. } => "Add to Library",
                Command::Delete { .. } => "Move to Trash",
                Command::CancelRule { .. } => "Cancel rule",
                Command::RecordInstead { .. } => "Record instead",
                Command::Cancel { recording }
                    if s.recorder.as_ref().is_some_and(|r| {
                        r.recordings.iter().any(|j| {
                            j.id == *recording && j.status == Status::Recording
                        })
                    }) =>
                {
                    "Stop recording"
                }
                Command::Cancel { .. } => "Skip airing",
                _ => "Confirm",
            },
            Message::Send(command.clone()),
            true,
        ));
    } else if let Some(q) = s.search.as_deref() {
        body = body.push(keyboard(c, q, s.draft.is_some()));
    } else if let Some(d) = &s.draft {
        if pinned_draft.is_none() {
            body = body.push(editor::heading(c, d));
        }
        body = body.push(editor(c, d));
    } else {
        body = body.push(match s.page {
            Page::Guide => guide(c, s),
            Page::Station(id) => station_page(c, s, id, None),
            Page::Programme(id, p) => station_page(c, s, id, Some(p)),
            Page::Library(filter) => recordings(c, s, filter),
            Page::Rules => rules(c, s),
            Page::Recording(id) => recording(c, s, id),
        });
    }
    let scroll = |content: Face<'a>| {
        scrollable(content)
            .width(Length::Fill)
            .style(theme::Scrollable::style())
            .id(Id::from(s.scene()))
            .height(Length::Fill)
    };
    let content: Face<'_> = if let Some(d) = pinned_draft {
        let head = row![
            action(c, "back", "Back", Message::Back, false),
            editor::heading(c, d)
        ]
        .spacing(gap(c) * 1.4)
        .align_y(Alignment::Center)
        .width(Length::Fill);
        column![
            head,
            scroll(
                body.width(Length::Fill)
                    .padding(iced::Padding::ZERO.right(c.scale(17.)))
                    .into()
            )
        ]
        .spacing(gap(c) * 1.35)
        .padding(c.inset())
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else if pinned {
        // Leave the right margin inside the scroller. Its thumb must
        // never cover a programme or the focus ring on the final tile.
        let margin = iced::Padding::ZERO.right(c.inset());
        column![
            container(top).padding(margin),
            container(guide::header(c, s)).padding(margin),
            scroll(body.padding(margin).into())
        ]
        .spacing(gap(c))
        .padding(iced::Padding::new(c.inset()).right(0.))
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    } else {
        scroll(
            column![top, body]
                .spacing(gap(c) * 1.4)
                .padding(c.inset())
                .width(Length::Fill)
                .into(),
        )
        .into()
    };
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| c.page())
        .into()
}

fn keyboard<'a>(c: Context<'a>, q: &'a str, timer: bool) -> Face<'a> {
    use crate::domains::search::keyboard::TenFootKeyboardState;
    let mut keys = column![c.label(
        if q.is_empty() {
            if timer {
                "Recording title"
            } else {
                "Find a channel or programme"
            }
        } else {
            q
        },
        size(c, 24.)
    )]
    .spacing(gap(c));
    for (y, line) in TenFootKeyboardState::rows().iter().enumerate() {
        let mut row = row![].spacing(gap(c));
        for (x, k) in line.iter().copied().enumerate() {
            let label = if k == Key::Done {
                "Cancel".into()
            } else if timer && k == Key::Search {
                "Use title".into()
            } else {
                k.label()
            };
            row = row.push(action(
                c,
                format!("key-{y}-{x}"),
                label,
                Message::Key(k),
                k == Key::Search,
            ));
        }
        keys = keys.push(row.wrap());
    }
    keys.into()
}

fn pages(
    c: Context<'_>,
    offset: usize,
    total: usize,
    n: usize,
    library: bool,
) -> Face<'_> {
    let goto = |at| {
        if library {
            Message::More(at)
        } else {
            Message::Offset(at)
        }
    };
    let mut pager = row![].align_y(Alignment::Center).spacing(gap(c));
    if offset > 0 {
        pager = pager.push(action(
            c,
            "prev",
            "Previous",
            goto(offset.saturating_sub(n)),
            false,
        ));
    }
    if total > 0 {
        pager = pager.push(c.muted(
            format!(
                "{}–{} of {total}",
                (offset + 1).min(total),
                (offset + n).min(total)
            ),
            size(c, 15.),
        ));
    }
    if offset + n < total {
        pager = pager.push(action(c, "next", "Next", goto(offset + n), false));
    }
    pager.into()
}

fn gone(c: Context<'_>) -> Face<'_> {
    c.muted("This selection is no longer available. Go back to see the latest listings.",size(c,17.)).into()
}

fn status(status: Status) -> &'static str {
    match status {
        Status::Upcoming => "Upcoming",
        Status::Conflict => "Conflict",
        Status::Recording => "Recording now",
        Status::Finalizing => "Finishing",
        Status::Completed => "Recorded",
        Status::Partial => "Partial",
        Status::Failed => "Failed",
        Status::Cancelled => "Cancelled",
        Status::Deleted => "Trash",
    }
}
fn kind(s: &Schedule) -> &'static str {
    match s {
        Schedule::Now { .. } => "Record now",
        Schedule::Programme { .. } => "One programme",
        Schedule::Series { new_only: true, .. } => "New episodes",
        Schedule::Series { .. } => "Series",
        Schedule::Timer { weekdays, .. } if !weekdays.is_empty() => {
            "Weekly timer"
        }
        Schedule::Timer { .. } => "Timer",
    }
}
