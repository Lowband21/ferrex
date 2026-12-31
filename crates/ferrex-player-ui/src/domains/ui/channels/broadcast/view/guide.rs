//! One time scale across the guide. The channel rail always opens the whole
//! schedule, including overlapping broadcasts and short interstitials.
use super::super::window::{STEP, Slot, Window};
use super::*;
use crate::domains::ui::channels::mark;
use ferrex_player_kit::label;
use iced::Size;
use iced::widget::{Space, column};

mod details;
mod focus;
mod timeline;

pub(super) use details::{primary, station_page};
pub(crate) use focus::{Grid, grid};
use timeline::{axis, badge, gap_timer, guide_row};

#[derive(Clone, Copy)]
struct Columns {
    tv: bool,
    stacked: bool,
    rail: f32,
    track: f32,
    height: f32,
}

impl Columns {
    fn new(c: Context<'_>) -> Self {
        let tv = c.root.interface_mode.is_tenfoot();
        let width = c.bounds.width - 2. * c.inset();
        let rail = c.scale(if tv { 352. } else { 265. });
        let track = width - rail - gap(c);
        let stacked = track < c.scale(size(c, 512.));
        Self {
            tv,
            stacked,
            rail,
            track,
            height: c.scale(size(c, 68.)),
        }
    }
    fn meta(self) -> Type {
        if self.tv { Type::Heading } else { Type::Small }
    }
    fn title(self) -> Type {
        if self.tv {
            Type::Statement
        } else {
            Type::Heading
        }
    }
}

fn filters<'a>(c: Context<'a>, s: &'a Live, layout: Columns) -> Face<'a> {
    let mut controls = row![].spacing(gap(c) * 0.7).align_y(Alignment::Center);
    if !layout.tv {
        controls = controls.push(
            text_input("Channel, programme or category", &s.query)
                .on_input(|q| ui(Message::Query(q)))
                .on_submit(ui(Message::Search))
                .style(theme::TextInput::style())
                .size(c.scale(16.))
                .padding(gap(c))
                .width(
                    (c.bounds.width - c.inset() * 2. - c.scale(94.))
                        .max(c.scale(100.))
                        .min(if layout.stacked {
                            c.bounds.width
                        } else {
                            c.scale(304.)
                        }),
                ),
        );
    }
    let find = if layout.tv {
        Message::Find
    } else {
        Message::Search
    };
    controls =
        controls.push(tool(c, "find", Icon::Search, "Search", find, false));
    if !s.term.is_empty() {
        controls = controls.push(tool(
            c,
            "clear-query",
            Icon::X,
            "Clear search",
            Message::ClearSearch,
            false,
        ));
    }
    controls
        .push(tool(
            c,
            "favourite",
            Icon::Star,
            "Favourites",
            Message::Favourites,
            s.favourites,
        ))
        .push(tool(
            c,
            "hidden",
            Icon::EyeOff,
            "Show hidden",
            Message::Hidden,
            s.hidden,
        ))
        .wrap()
        .into()
}

fn dates<'a>(c: Context<'a>, s: &Live, g: &Guide) -> Face<'a> {
    let window = s.window(g);
    let range = if !s.term.is_empty() {
        return row![
            c.label(format!("Results for “{}”", s.term), size(c, 19.)),
            c.muted(
                format!(
                    "{} – {}",
                    stamp(g.start, "%a %-d %b"),
                    stamp(g.end, "%a %-d %b")
                ),
                size(c, 16.)
            ),
        ]
        .spacing(gap(c))
        .align_y(Alignment::Center)
        .wrap()
        .into();
    } else if s.start.is_none() && Columns::new(c).stacked {
        format!("Now & next   ·   {}", when(g.now))
    } else if stamp(window.start, "%F") != stamp(window.end, "%F") {
        format!("{} – {}", when(window.start), when(window.end))
    } else if Columns::new(c).stacked {
        format!("{} – {}", when(window.start), time(window.end))
    } else {
        stamp(window.start, "%A  %-d %B")
    };
    let compact = Columns::new(c).stacked;
    let mut dates = row![].spacing(gap(c) * 0.8).align_y(Alignment::Center);
    if !compact {
        dates = dates.push(c.label(range.clone(), size(c, 20.)));
    }
    dates = dates.push(tool(
        c,
        "now",
        Icon::Clock,
        "Now",
        Message::Start(None),
        s.start.is_none(),
    ));
    for (key, label, icon, step) in [
        ("yesterday", "−1 day", Icon::Calendar, -DAY),
        ("earlier", "Earlier", Icon::ChevronLeft, -SPAN),
        ("later", "Later", Icon::ChevronRight, SPAN),
        ("tomorrow", "+1 day", Icon::Calendar, DAY),
    ] {
        let at = move_start(window.start, step);
        if at >= g.now - DAY + 60 && at + SPAN <= g.now + 21 * DAY {
            dates = dates.push(tool(
                c,
                key,
                icon,
                label,
                Message::Start(Some(at)),
                false,
            ));
        }
    }
    if compact {
        column![c.label(range, size(c, 18.)), dates.wrap()]
            .spacing(c.scale(5.))
            .into()
    } else {
        dates.wrap().into()
    }
}

/// Keep the selected title readable without hiding the grid or moving its
/// time axis. This uses the very same focus ID as the remote's Select action.
fn selection<'a>(c: Context<'a>, s: &Live, g: &'a Guide) -> Face<'a> {
    let shell = &c.root.domains.ui.state.tenfoot_shell;
    let selected = shell
        .remote
        .get(&s.scene())
        .and_then(|point| point.focus.clone())
        .unwrap_or_else(|| s.preferred());
    let kit = c.root.domains.ui.state.size_provider.kit();
    for channel in &g.channels {
        for slot in s.window(g).slots(channel) {
            let Some(p) = slot.shows.first() else {
                if gap_timer(s, g, channel, &slot)
                    .is_some_and(|id| key(id) == selected)
                {
                    return column![
                        label(
                            &kit,
                            format!("{}   ·   No listings", channel.name)
                        )
                        .size(Type::Heading)
                        .ink(Ink::Soft)
                        .right()
                        .fill(),
                        label(
                            &kit,
                            format!(
                                "Set timer from {}",
                                time((slot.start.max(g.now) + 59) / 60 * 60)
                            )
                        )
                        .size(Type::Statement)
                        .medium()
                        .right()
                        .fill(),
                    ]
                    .spacing(c.scale(2.))
                    .into();
                }
                continue;
            };
            if key(p.id.to_string()) != selected {
                continue;
            }
            let (flag, ink) = badge(s, p, p.start <= g.now && g.now < p.end);
            let (title, meta) = if slot.shows.len() > 1 {
                let names = slot
                    .shows
                    .iter()
                    .take(3)
                    .map(|p| p.title.as_str())
                    .collect::<Vec<_>>();
                (
                    names.join("   ·   "),
                    format!(
                        "{}   ·   {} – {}   ·   {} listings",
                        channel.name,
                        time(slot.start),
                        time(slot.end),
                        slot.shows.len()
                    ),
                )
            } else {
                let meta = format!(
                    "{}   ·   {} – {}",
                    channel.name,
                    time(p.start),
                    ending_label(p.start, p.end, p.end_inferred)
                );
                (
                    programme(p),
                    if flag.is_empty() {
                        meta
                    } else {
                        format!("{meta}   ·   {flag}")
                    },
                )
            };
            let details = column![
                label(&kit, meta)
                    .size(Type::Heading)
                    .ink(ink)
                    .right()
                    .fill(),
                label(&kit, title)
                    .size(Type::Statement)
                    .medium()
                    .lines(2)
                    .right()
                    .fill(),
            ]
            .spacing(c.scale(2.));
            return details.into();
        }
    }
    stations(c, g)
}

fn stations<'a>(c: Context<'a>, g: &'a Guide) -> Face<'a> {
    let mut controls = row![].spacing(gap(c) * 2.).align_y(Alignment::Center);
    for b in &g.sources {
        let capacity = match b.streams {
            Some(0) if b.problem.is_none() && g.initializing => {
                "Loading channels…".to_owned()
            }
            Some(0) => "Unavailable".to_owned(),
            Some(n) => format!("{} of {n} in use", b.in_use),
            None => format!("{} in use", b.in_use),
        };
        let color = if b.problem.is_some() {
            word::attention()
        } else {
            c.palette.muted
        };
        controls = controls.push(
            row![
                icon_text_with_size(Icon::Tv, c.scale(size(c, 15.)))
                    .color(color),
                c.muted(format!("{}   ·   {capacity}", b.name), size(c, 14.))
                    .color(color),
            ]
            .spacing(gap(c) * 0.75)
            .align_y(Alignment::Center),
        );
    }
    controls.wrap().into()
}

pub(super) fn pin_header(c: Context<'_>, s: &Live) -> bool {
    !Columns::new(c).stacked
        && s.term.is_empty()
        && s.guide.as_ref().is_some_and(|g| {
            !g.channels.is_empty()
                && g.sources.len() <= 2
                && g.sources.iter().all(|b| b.problem.is_none())
        })
        && c.bounds.height > c.scale(size(c, 503.))
}

pub(super) fn header<'a>(c: Context<'a>, s: &'a Live) -> Face<'a> {
    let layout = Columns::new(c);
    let filters = filters(c, s, layout);
    let mut list = column![].spacing(gap(c) * 0.72);
    let Some(g) = &s.guide else {
        return list.push(filters).into();
    };
    if g.sources.is_empty() {
        return list.into();
    }
    if layout.tv
        && !layout.stacked
        && s.term.is_empty()
        && !g.channels.is_empty()
        && g.sources.len() <= 2
        && g.sources.iter().all(|b| b.problem.is_none())
    {
        list = list.push(
            row![
                container(filters).width(c.scale(626.)),
                container(selection(c, s, g))
                    .width(Length::Fill)
                    .height(c.scale(84.))
                    .align_x(Alignment::End)
                    .align_y(Alignment::Center)
                    .clip(true)
            ]
            .align_y(Alignment::Center)
            .spacing(gap(c)),
        );
    } else if !layout.stacked
        && g.sources.len() == 1
        && s.term.is_empty()
        && c.bounds.width >= c.scale(if layout.tv { 1260. } else { 1130. })
        && g.sources[0].name.chars().count() <= 20
    {
        list = list.push(
            row![filters, Space::new().width(Length::Fill), stations(c, g)]
                .spacing(gap(c))
                .align_y(Alignment::Center),
        );
    } else {
        list = list.push(filters);
        if g.sources.iter().any(|source| source.problem.is_some()) {
            list = list.push(stations(c, g));
        }
    }
    for source in &g.sources {
        if let Some(error) = &source.problem {
            list = list.push(
                c.label(format!("{}  ·  {error}", source.name), size(c, 16.))
                    .color(word::attention()),
            );
        }
    }
    list = list.push(dates(c, s, g));
    if !layout.stacked && s.term.is_empty() && !g.channels.is_empty() {
        list = list.push(axis(c, layout, g, s.window(g)));
    }
    list.into()
}

pub(super) fn guide<'a>(c: Context<'a>, s: &'a Live) -> Face<'a> {
    let layout = Columns::new(c);
    let mut list =
        column![].spacing(gap(c) * if layout.stacked { 1.8 } else { 0.68 });
    let Some(g) = s.guide.as_ref() else {
        if s.show_loading() {
            list = list.push(c.muted("Loading guide…", size(c, 17.)));
        }
        return list.into();
    };
    if g.sources.is_empty() {
        let message = if g.recordings_available {
            "Open Recordings to see saved programmes."
        } else {
            "Ask the server administrator to set up Live TV and grant this account access."
        };
        list = list
            .push(c.label("No live sources available", size(c, 24.)))
            .push(c.muted(message, size(c, 17.)));
        if g.recordings_available {
            list = list.push(action(
                c,
                "saved",
                "Open Recordings",
                Message::Go(Page::Library(Filter::Saved)),
                true,
            ));
        }
        return list.into();
    }
    if g.channels.is_empty() {
        let hint = if g.initializing {
            "Loading channels and programmes…"
        } else if s.favourites && s.term.is_empty() {
            "No favourites yet. Choose a channel and select Favourite to pin it here."
        } else if !s.term.is_empty() {
            "No matching channels or programmes this week."
        } else {
            "No channels in this lineup. Check hidden channels or refresh the source."
        };
        list = list.push(c.muted(hint, size(c, 17.)));
        if s.favourites {
            list = list.push(action(
                c,
                "all-stations",
                "Show all channels",
                Message::Favourites,
                true,
            ));
        }
    }
    for channel in &g.channels {
        list = list.push(guide_row(c, s, g, channel, layout));
    }
    if s.offset > 0 || g.total > PAGE {
        list = list.push(pages(c, s.offset, g.total, PAGE, false));
    }
    if g.sources.len() > 1 || layout.stacked || !s.term.is_empty() {
        list = list.push(stations(c, g));
    }
    list.into()
}

fn source<'a>(s: &'a Live, ch: &Station) -> Option<&'a SourceStatus> {
    s.guide.as_ref()?.sources.iter().find(|b| b.id == ch.source)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gaps_open_a_timer_at_the_selected_minute_and_leave_viewers_alone() {
        let (mut s, station, _) = super::super::super::tests::fixture();
        s.start = Some(0);
        let can_select = |s: &Live, start, end| {
            let g = s.guide.as_ref().unwrap();
            gap_timer(
                s,
                g,
                &g.channels[0],
                &Slot {
                    start,
                    end,
                    shows: vec![],
                },
            )
            .is_some()
        };
        assert!(!can_select(&s, 0, 1800));
        assert!(!can_select(&s, 4600, 4740));
        assert!(can_select(&s, 4600, SPAN));
        let d = s.begin(station, None, Plan::TimerAt(4600)).unwrap();
        assert!(matches!(
            d.schedule,
            Schedule::Timer {
                start: 4620,
                end: 8220,
                ..
            }
        ));
        let mut next =
            s.guide.as_ref().unwrap().channels[0].programmes[0].clone();
        next.start = 5560;
        next.end = 7600;
        s.guide.as_mut().unwrap().channels[0].programmes.push(next);
        let d = s.begin(station, None, Plan::TimerAt(4600)).unwrap();
        assert!(matches!(
            d.schedule,
            Schedule::Timer {
                start: 4620,
                end: 5520,
                ..
            }
        ));
        s.guide.as_mut().unwrap().read_only = true;
        assert!(!can_select(&s, 4600, SPAN));
        s.guide.as_mut().unwrap().read_only = false;
        s.guide.as_mut().unwrap().sources[0].can_record = false;
        assert!(!can_select(&s, 4600, SPAN));
    }

    #[test]
    fn guide_only_offers_live_play_for_the_current_show() {
        let (mut s, station, show) = super::super::super::tests::fixture();
        assert_eq!(primary(&s, station, show), "watch");
        s.guide.as_mut().unwrap().now = 999;
        assert_eq!(primary(&s, station, show), "once");
        s.guide.as_mut().unwrap().read_only = true;
        assert_eq!(primary(&s, station, show), "station-page");
        s.guide.as_mut().unwrap().read_only = false;
        s.guide.as_mut().unwrap().sources[0].can_record = false;
        assert_eq!(primary(&s, station, show), "station-page");
        s.guide.as_mut().unwrap().now = 4600;
        assert_eq!(primary(&s, station, show), "more-showings");
    }
}
