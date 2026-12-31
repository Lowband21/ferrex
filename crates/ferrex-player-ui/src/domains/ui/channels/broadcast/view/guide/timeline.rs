//! Proportional station rows, a fixed channel rail and a common local time scale.
use super::*;
use iced::{
    Color,
    widget::{Row, column, stack},
};

// This layer never receives input. The line is subdued behind type, with a
// stronger tick in the gutter, and stops when browsing another time window.
struct Cursor {
    fraction: f32,
    ink: Color,
    axis: bool,
}
impl<M> iced::widget::canvas::Program<M> for Cursor {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::{Point, widget::canvas};
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let h = bounds.height;
        let w = bounds.width;
        if self.axis {
            frame.fill_rectangle(
                Point::new(0., h - 1.),
                Size::new(w, 1.),
                self.ink.scale_alpha(0.22),
            );
            for i in 0..=4 {
                frame.fill_rectangle(
                    Point::new((w - 1.) * i as f32 / 4., h - 7.),
                    Size::new(1., 7.),
                    self.ink.scale_alpha(0.7),
                );
            }
        }
        if (0.0..1.0).contains(&self.fraction) {
            let x = (w * self.fraction).round().clamp(0., (w - 2.).max(0.));
            if self.axis {
                frame.fill(
                    &canvas::Path::circle(Point::new(x + 1., h - 5.), 4.),
                    self.ink,
                );
            } else {
                // The boundary continues through the margins. Keep it clear
                // of the title and clock when the minute hand crosses them.
                for top in [0., h - 7.] {
                    frame.fill_rectangle(
                        Point::new(x, top),
                        Size::new(2., 7.),
                        self.ink,
                    );
                }
            }
        }
        vec![frame.into_geometry()]
    }
}

fn cursor<'a>(c: Context<'a>, g: &Guide, w: Window, axis: bool) -> Face<'a> {
    iced::widget::canvas(Cursor {
        fraction: (g.now - w.start) as f32 / SPAN as f32,
        ink: c.palette.accent,
        axis,
    })
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

pub(super) fn axis<'a>(
    c: Context<'a>,
    layout: Columns,
    g: &Guide,
    w: Window,
) -> Face<'a> {
    let clock = row![
        icon_text_with_size(Icon::Radio, c.scale(size(c, 16.)))
            .color(c.palette.accent),
        c.label(format!("Live   {}", time(g.now)), size(c, 15.))
            .color(c.palette.accent)
    ]
    .align_y(Alignment::Center)
    .spacing(gap(c) * 0.75)
    .width(layout.rail);
    let mut ticks = row![].width(Length::Fill);
    for n in 0..4 {
        let t = w.start + STEP * n;
        let mut tick = row![c.muted(time(t), size(c, 14.))].width(Length::Fill);
        if n == 3
            && timer::alternate(t).is_none()
            && timer::alternate(w.end).is_none()
        {
            tick = tick
                .push(Space::new().width(Length::Fill))
                .push(c.muted(time(w.end), size(c, 14.)));
        }
        ticks = ticks.push(tick);
    }
    let strip = stack![
        container(ticks)
            .padding(iced::Padding::ZERO.bottom(c.scale(9.)))
            .width(Length::Fill),
        cursor(c, g, w, true)
    ];
    row![clock, strip]
        .spacing(gap(c))
        .align_y(Alignment::Center)
        .into()
}

fn rail<'a>(
    c: Context<'a>,
    g: &'a Guide,
    ch: &'a Station,
    layout: Columns,
    more: usize,
) -> Face<'a> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let source = g
        .sources
        .iter()
        .find(|b| b.id == ch.source)
        .map_or("", |b| b.name.as_str());
    let detail = if ch.hidden {
        "Hidden".to_owned()
    } else if more > 0 {
        format!("+{more} listings")
    } else if g.sources.len() > 1 {
        source.to_owned()
    } else {
        ch.group.clone().unwrap_or_else(|| {
            if ch.number.is_empty() {
                "Schedule".into()
            } else {
                String::new()
            }
        })
    };
    let width = if layout.stacked {
        Length::Fill
    } else {
        Length::Fixed(layout.rail)
    };
    let mut line = row![].spacing(gap(c) * 0.5).align_y(Alignment::Center);
    if ch.favourite {
        line = line.push(
            icon_text_with_size(Icon::Star, c.scale(size(c, 14.)))
                .color(c.palette.accent),
        );
    }
    if !ch.number.is_empty() {
        line = line.push(
            label(&kit, format!("CH {}", shorten(&ch.number, 7)))
                .medium()
                .size(layout.meta())
                .ink(Ink::Live),
        );
    }
    line = line
        .push(
            label(&kit, detail)
                .size(layout.meta())
                .ink(Ink::Soft)
                .fill(),
        )
        .push(
            icon_text_with_size(Icon::ChevronRight, c.scale(size(c, 13.)))
                .color(c.palette.muted),
        );
    let name = column![
        label(&kit, ch.name.clone())
            .size(if layout.tv {
                Type::Title
            } else {
                Type::Heading
            })
            .medium()
            .fill(),
        line
    ]
    .spacing(c.scale(3.))
    .width(Length::Fill);
    let mark = mark::mark(
        &ch.name,
        Size::new(c.scale(size(c, 65.)), c.scale(size(c, 46.))),
        c.scale(4.),
    );
    let station_card = cell(
        c,
        format!("station-{}", ch.id),
        row![mark, name].spacing(gap(c)).align_y(Alignment::Center),
        Message::Go(Page::Station(ch.id)),
        layout.height,
        false,
        gap(c) * 0.9,
    );
    let watch = cell(
        c,
        format!("watch-{}", ch.id),
        column![
            icon_text_with_size(Icon::Play, c.scale(size(c, 19.)))
                .color(word::lead()),
            c.label("Watch", size(c, 12.))
        ]
        .align_x(Alignment::Center)
        .spacing(c.scale(5.)),
        playback::message(Action::Watch(Tune::Channel { channel: ch.id })),
        layout.height,
        false,
        0.,
    );
    row![station_card, container(watch).width(c.scale(size(c, 57.)))]
        .spacing(gap(c) * 0.48)
        .align_y(Alignment::Center)
        .width(width)
        .into()
}

fn cell<'a>(
    c: Context<'a>,
    id: impl AsRef<str>,
    content: impl Into<Face<'a>>,
    m: Message,
    height: f32,
    on: bool,
    padding: f32,
) -> Face<'a> {
    let id = key(id);
    let dispatch = ui(m);
    let palette = c.palette;
    let body = container(content)
        .clip(true)
        .center_x(Length::Fill)
        .center_y(height);
    let listing = button(body)
        .padding([0., padding])
        .width(Length::Fill)
        .height(height)
        .on_press(dispatch.clone())
        .style(move |_, state| {
            let hover = matches!(
                state,
                button::Status::Hovered | button::Status::Pressed
            );
            let bg = if hover {
                palette.raised
            } else if on {
                palette.accent.scale_alpha(0.05)
            } else {
                palette.panel
            };
            button::Style {
                background: Some(bg.into()),
                border: Border {
                    radius: Default::default(),
                    width: 1.,
                    color: if hover {
                        palette.ink
                    } else if on {
                        palette.accent.scale_alpha(0.62)
                    } else {
                        palette.line.scale_alpha(0.42)
                    },
                },
                text_color: palette.ink,
                ..Default::default()
            }
        });
    couch_action_with_ring(
        container(listing).width(Length::Fill).id(id.clone()),
        dispatch,
        c.scale(1.),
        id,
        palette.ink,
    )
}

pub(super) fn badge(s: &Live, p: &Programme, on: bool) -> (&'static str, Ink) {
    match s.planned(p.id).map(|j| j.status) {
        Some(Status::Upcoming) => ("Scheduled", Ink::Good),
        Some(Status::Conflict) => ("Conflict", Ink::Attention),
        Some(Status::Recording) => ("Recording", Ink::Danger),
        Some(Status::Finalizing) => ("Finishing", Ink::Good),
        _ if on => ("Now", Ink::Live),
        _ if p.new == Some(true) => ("New", Ink::Live),
        _ => ("", Ink::Soft),
    }
}

struct Listing<'a> {
    layout: Columns,
    station: Uuid,
    show: &'a Programme,
    width: f32,
    prefix: &'static str,
}

fn tile<'a>(c: Context<'a>, s: &Live, g: &Guide, t: Listing<'a>) -> Face<'a> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let p = t.show;
    let on = p.start <= g.now && g.now < p.end;
    let scheduled = s.planned(p.id);
    let short = t.width < c.scale(size(c, 103.));
    let thin = t.width < c.scale(size(c, 58.));
    let wide = t.width >= c.scale(size(c, 195.));
    let (flag, ink) = badge(s, p, on);
    let mut info = row![].align_y(Alignment::Center).spacing(gap(c) * 0.68);
    if !t.prefix.is_empty() {
        info = info.push(
            label(&kit, t.prefix)
                .size(t.layout.meta())
                .medium()
                .ink(if on { Ink::Live } else { Ink::Soft }),
        );
    }
    let flag_visible =
        !flag.is_empty() && flag != t.prefix && (wide || scheduled.is_some());
    if flag_visible {
        let visible = if short && scheduled.is_some() {
            if flag == "Conflict" { "!" } else { "●" }
        } else {
            flag
        };
        info = info
            .push(label(&kit, visible).size(t.layout.meta()).medium().ink(ink));
    }
    let day = !s.term.is_empty()
        || stamp(p.start, "%F") != stamp(g.now, "%F") && t.layout.stacked;
    let start = if day {
        stamp(p.start, "%a %-d  %H:%M")
    } else {
        time(p.start)
    };
    if !flag_visible || wide {
        let duration = if wide
            || (!short && !flag_visible && t.width >= c.scale(size(c, 135.)))
        {
            if t.layout.stacked {
                format!(
                    "{start} – {}",
                    ending_label(p.start, p.end, p.end_inferred)
                )
            } else {
                let estimate = if p.end_inferred { "≈" } else { "" };
                format!("{start} – {estimate}{}", time(p.end))
            }
        } else {
            start
        };
        info = info.push(
            label(&kit, duration)
                .size(t.layout.meta())
                .ink(Ink::Soft)
                .fill(),
        );
    }
    let title = label(&kit, programme(p))
        .size(t.layout.title())
        .medium()
        .fill();
    let mut body = column![info, title].spacing(c.scale(3.));
    if t.layout.stacked && on && !p.end_inferred {
        let ratio = (g.now - p.start) as f32 / (p.end - p.start).max(1) as f32;
        body = body.push(
            progress_bar(0.0..=1.0, ratio.clamp(0., 1.))
                .style(theme::Progress::style())
                .girth(c.scale(3.))
                .length(Length::Fill),
        );
    }
    let narrow = if scheduled.is_some() && flag == "Conflict" {
        "!"
    } else if scheduled.is_some() {
        "●"
    } else {
        "…"
    };
    let content: Face<'a> = if thin {
        label(&kit, narrow)
            .medium()
            .fill()
            .center()
            .ink(ink)
            .size(t.layout.title())
            .into()
    } else {
        body.into()
    };
    let item = cell(
        c,
        p.id.to_string(),
        content,
        Message::Go(Page::Programme(t.station, p.id)),
        t.layout.height,
        on,
        if thin {
            0.
        } else if short {
            c.scale(4.)
        } else {
            gap(c) * 1.06
        },
    );
    if !t.layout.tv && !t.layout.stacked {
        iced::widget::tooltip(
            item,
            container(
                column![c.muted(times(p), 14.), c.label(programme(p), 17.)]
                    .spacing(c.scale(4.)),
            )
            .max_width(c.scale(390.))
            .padding(gap(c))
            .style(move |_| c.palette.panel(c.palette.raised)),
            iced::widget::tooltip::Position::Top,
        )
        .delay(std::time::Duration::from_millis(360))
        .into()
    } else {
        item
    }
}

// A short blank still occupies its exact interval. Avoid adding an
// invisible remote stop there. Timers are always available on the station.
pub(super) fn gap_timer(
    s: &Live,
    g: &Guide,
    ch: &Station,
    slot: &Slot<'_>,
) -> Option<String> {
    if !slot.shows.is_empty()
        || slot.end <= g.now
        || slot.end - slot.start < 10 * 60
        || s.read_only()
        || !source(s, ch).is_some_and(|v| v.can_record)
    {
        return None;
    }
    let w = s.window(g);
    Some(if (slot.start, slot.end) == (w.start, w.end) {
        format!("timer-{}", ch.id)
    } else {
        format!("timer-{}-{}", ch.id, slot.start)
    })
}

fn span<'a>(
    c: Context<'a>,
    s: &Live,
    g: &Guide,
    ch: &Station,
    layout: Columns,
    slot: Slot<'a>,
) -> Face<'a> {
    let n = (slot.end - slot.start) as u16;
    let width = layout.track * n as f32 / SPAN as f32;
    let body: Face<'a> =
        match (slot.shows.as_slice(), gap_timer(s, g, ch, &slot)) {
            ([], Some(id)) => {
                let roomy = width >= c.scale(size(c, 108.));
                let timer =
                    icon_text_with_size(Icon::Clock, c.scale(size(c, 16.)))
                        .color(c.palette.muted);
                let mut content =
                    row![timer].align_y(Alignment::Center).spacing(c.scale(5.));
                if roomy {
                    content = content.push(c.muted("Set timer", size(c, 14.)));
                }
                let at = slot.start.max(g.now);
                let item = cell(
                    c,
                    id,
                    content,
                    Message::New(ch.id, None, Plan::TimerAt(at)),
                    layout.height,
                    false,
                    0.,
                );
                if layout.tv {
                    item
                } else {
                    iced::widget::tooltip(
                        item,
                        container(c.label(
                            format!(
                                "No listings   ·   Set a timer from {}",
                                time((at + 59) / 60 * 60)
                            ),
                            15.,
                        ))
                        .padding(gap(c))
                        .style(move |_| c.palette.panel(c.palette.raised)),
                        iced::widget::tooltip::Position::Top,
                    )
                    .delay(std::time::Duration::from_millis(360))
                    .into()
                }
            }
            ([], _) if width < c.scale(size(c, 120.)) => {
                Space::new().height(layout.height).into()
            }
            ([], _) => container(c.muted("No listings", size(c, 14.)))
                .center_x(Length::Fill)
                .center_y(layout.height)
                .into(),
            ([p], _) => tile(
                c,
                s,
                g,
                Listing {
                    layout,
                    station: ch.id,
                    show: p,
                    width,
                    prefix: "",
                },
            ),
            (items, _) => {
                let kit = c.root.domains.ui.state.size_provider.kit();
                let count = items.len();
                let label_text = if width < c.scale(size(c, 72.)) {
                    format!("+{count}")
                } else {
                    format!("{count} listings")
                };
                let mut body = column![].spacing(c.scale(3.));
                if width >= c.scale(size(c, 98.)) {
                    body = body.push(
                        label(
                            &kit,
                            format!(
                                "{} – {}",
                                time(slot.start),
                                time(slot.end)
                            ),
                        )
                        .size(layout.meta())
                        .ink(Ink::Soft)
                        .fill(),
                    );
                }
                let conflict = items.iter().any(|p| {
                    s.planned(p.id)
                        .is_some_and(|j| j.status == Status::Conflict)
                });
                let on = slot.start <= g.now && g.now < slot.end;
                let caption = label(&kit, label_text)
                    .size(layout.meta())
                    .medium()
                    .ink(if conflict { Ink::Attention } else { Ink::Live })
                    .center()
                    .fill();
                cell(
                    c,
                    items[0].id.to_string(),
                    body.push(caption),
                    Message::Go(Page::Station(ch.id)),
                    layout.height,
                    on,
                    c.scale(2.),
                )
            }
        };
    let padding = (gap(c) * 0.29).min(width * 0.12);
    container(body)
        .width(Length::FillPortion(n))
        .padding([0., padding])
        .clip(true)
        .into()
}

fn missing<'a>(
    c: Context<'a>,
    g: &Guide,
    ch: &Station,
    layout: Columns,
) -> Face<'a> {
    let record = !live(c.root).read_only()
        && live(c.root).window(g).end > g.now
        && g.sources.iter().any(|b| b.id == ch.source && b.can_record);
    let mut row = row![
        c.muted(
            if g.initializing {
                "Loading listings…"
            } else {
                "No guide information"
            },
            size(c, 15.)
        )
        .width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(gap(c));
    if record {
        row = row.push(action(
            c,
            format!("timer-{}", ch.id),
            "Set timer",
            Message::New(ch.id, None, Plan::Timer),
            false,
        ));
    }
    container(row)
        .center_y(layout.height)
        .padding([0., gap(c)])
        .width(Length::Fill)
        .into()
}

pub(super) fn guide_row<'a>(
    c: Context<'a>,
    s: &'a Live,
    g: &'a Guide,
    ch: &'a Station,
    layout: Columns,
) -> Face<'a> {
    let w = s.window(g);
    let search = !s.term.is_empty();
    if search || layout.stacked {
        // A list has no proportional clock axis. A gap in the source must
        // never promote the first future airing to "Now".
        let live = !search && s.start.is_none();
        let mut rows = column![].spacing(gap(c) * 0.45).width(Length::Fill);
        let mut visible = 0;
        for p in &ch.programmes {
            let prefix = if live {
                if p.end <= g.now {
                    continue;
                }
                if p.start <= g.now { "Now" } else { "Next" }
            } else {
                ""
            };
            if live && prefix == "Next" && visible == 0 {
                rows = rows.push(
                    c.muted("Now   ·   No current listing", size(c, 14.)),
                );
            }
            rows = rows.push(tile(
                c,
                s,
                g,
                Listing {
                    layout,
                    station: ch.id,
                    show: p,
                    width: if layout.stacked {
                        c.bounds.width - 2. * c.inset()
                    } else {
                        layout.track
                    },
                    prefix,
                },
            ));
            visible += 1;
            if prefix == "Next" || visible >= 3 {
                break;
            }
        }
        if visible == 0 {
            rows = rows.push(missing(c, g, ch, layout));
        }
        let station = rail(
            c,
            g,
            ch,
            layout,
            if live {
                0
            } else {
                ch.programmes.len().saturating_sub(visible)
            },
        );
        return if layout.stacked {
            column![station, rows].spacing(c.scale(4.)).into()
        } else {
            row![station, rows].spacing(gap(c)).into()
        };
    }
    let slots = w.slots(ch);
    let station = rail(c, g, ch, layout, 0);
    let lane: Face<'a> = if slots.iter().all(|slot| slot.shows.is_empty()) {
        missing(c, g, ch, layout)
    } else {
        let programmes = Row::with_children(
            slots
                .into_iter()
                .map(|slot| span(c, s, g, ch, layout, slot))
                .collect::<Vec<_>>(),
        )
        .width(Length::Fill);
        stack![programmes, cursor(c, g, w, false)].into()
    };
    row![station, lane]
        .spacing(gap(c))
        .align_y(Alignment::Center)
        .into()
}
