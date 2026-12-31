use super::super::authoring::personal::PresentationContext as Context;
use super::*;
use crate::common::ui_utils::icon_text_with_size;
use crate::domains::ui::theme;
use crate::domains::ui::widgets::keyboard_action::couch_action_with_ring;
use ferrex_player_kit::{Icon, Ink, Type, word};
mod editor;
mod guide;
mod recorder;
use chrono::{DateTime, Local};
use editor::editor;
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
            "broadcast:{}:{:?}:{}:{}:{}:{}",
            self.visit,
            self.page,
            self.search.is_some(),
            self.draft.is_some(),
            self.confirmation.is_some(),
            self.list_offset + self.offset
        )
    }
    pub(crate) fn preferred(&self) -> Id {
        key(if self.search.is_some() {
            "key-0-0"
        } else if self.draft.is_some() || self.confirmation.is_some() {
            "back"
        } else {
            match self.page {
                Page::Guide => "find",
                Page::Library(_) => "recordings",
                Page::Rules => "rules",
                Page::Station(_) | Page::Programme(..) => "watch",
                _ => "back",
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
                    radius: 6.0.into(),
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

fn action<'a>(
    c: Context<'a>,
    id: impl AsRef<str>,
    label: impl Into<String>,
    m: Message,
    selected: bool,
) -> Face<'a> {
    card(
        c,
        id,
        c.label(label.into(), size(c, 16.)),
        m,
        selected,
        Length::Shrink,
    )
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
    DateTime::from_timestamp(seconds, 0)
        .map(|d| d.with_timezone(&Local).format(format).to_string())
        .unwrap_or_default()
}
fn when(seconds: i64) -> String {
    stamp(seconds, "%a %-d %b  %H:%M")
}
fn time(seconds: i64) -> String {
    stamp(seconds, "%H:%M")
}
fn times(p: &Programme) -> String {
    format!("{} – {}", when(p.start), time(p.end))
}
fn shorten(t: &str, n: usize) -> String {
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
    let mut s = p.title.clone();
    if let (Some(season), Some(episode)) = (p.season, p.episode) {
        s.push_str(&format!("  ·  S{season} E{episode}"));
    }
    if let Some(sub) = &p.subtitle
        && sub != &p.title
    {
        s.push_str("  ·  ");
        s.push_str(sub);
    }
    s
}

pub(crate) fn entry(c: Context<'_>) -> Face<'_> {
    row![
        action(c, "open", "Live TV", Message::Open(Page::Guide), false),
        action(
            c,
            "library",
            "Recordings",
            Message::Open(Page::Library(Filter::All)),
            false
        )
    ]
    .spacing(gap(c))
    .wrap()
    .into()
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
                    radius: c.scale(7.).into(),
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
        action(c, "back", "Back", Message::Back, false)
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
        top = top
            .push(tool(
                c,
                "guide",
                Icon::Radio,
                "Live TV",
                Message::Go(Page::Guide),
                matches!(
                    s.page,
                    Page::Guide | Page::Programme(..) | Page::Station(_)
                ),
            ))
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
            if s.loading.is_some() {
                "Refreshing…"
            } else {
                "Refresh"
            },
            Message::Refresh,
            s.loading.is_some(),
        ));
    }
    // A wrapping row lays out a fill-width spacer as a whole row.
    let top: Face<'a> = if spread {
        top.width(Length::Fill).into()
    } else {
        top.wrap().into()
    };
    container(top)
        .padding(c.scale(4.))
        .width(Length::Fill)
        .style(move |_| container::Style {
            border: Border {
                radius: c.scale(10.).into(),
                ..Default::default()
            },
            ..c.palette.panel(c.palette.panel)
        })
        .into()
}

fn body(c: Context<'_>) -> Face<'_> {
    let s = live(c.root);
    let mut body = column![].spacing(gap(c) * 1.5);
    let modal =
        s.confirmation.is_some() || s.search.is_some() || s.draft.is_some();
    let top = navigation(c, s, modal);
    if s.writing.is_some() {
        body = body.push(c.muted("Saving…", size(c, 17.)));
    }
    if let Some(error) = s.error.as_ref() {
        body = body.push(c.label(error.as_str(), size(c, 17.)));
        if let Some(command) = s.uncertain.clone() {
            body = body.push(action(
                c,
                "retry-schedule",
                "Retry same request",
                Message::Send(command),
                false,
            ));
        }
    } else if let Some(notice) = &s.notice
        && !modal
    {
        body = body.push(c.muted(notice.as_str(), size(c, 16.)));
    }
    if let Some((text, command)) = &s.confirmation {
        body = body.push(c.label(text.as_str(), size(c, 23.))).push(action(
            c,
            "confirm",
            "Confirm",
            Message::Send(command.clone()),
            true,
        ));
    } else if let Some(q) = s.search.as_deref() {
        body = body.push(keyboard(c, q, s.draft.is_some()));
    } else if let Some(d) = &s.draft {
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
    let content = column![top, body]
        .spacing(gap(c) * 2.)
        .padding(c.inset())
        .width(Length::Fill);
    container(
        scrollable(content)
            .style(theme::Scrollable::style())
            .id(Id::from(s.scene()))
            .height(Length::Fill),
    )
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

fn details<'a>(c: Context<'a>, p: &'a Programme) -> Face<'a> {
    let mut tags = vec![times(p)];
    if let Some(new) = p.new {
        tags.push(if new { "New" } else { "Repeat" }.into());
    }
    tags.extend(p.categories.iter().take(4).cloned());
    let mut info = column![
        c.label(programme(p), size(c, 22.)),
        c.muted(tags.join("   ·   "), size(c, 16.))
    ]
    .spacing(gap(c));
    if let Some(description) = p.description.as_deref() {
        info = info.push(c.label(description, size(c, 17.)));
    }
    panel(c, info)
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
