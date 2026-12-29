use super::*;
use crate::common::ui_utils::{elide_label, icon_text_with_size, label_width};
use ferrex_design::palette::Seed;
use ferrex_player_kit::{tone, word};
use iced::widget::canvas;
use iced::{
    Alignment, Border, Color, ContentFit, Element, Font,
    Length::Fill,
    Padding, Size,
    widget::{
        Space, Stack, button, column, container, image, mouse_area, opaque,
        responsive, row, text,
    },
};
use lucide_icons::Icon;

type Face = Element<'static, DomainMessage>;

fn clock(at: Duration) -> String {
    let ms = u64::try_from(at.as_millis()).unwrap_or(u64::MAX);
    let mut label = ferrex_presentation::detail_page::clock_label(ms);
    if label.starts_with('0') {
        label.remove(0);
    }
    label
}

fn medium() -> Font {
    Font {
        weight: iced::font::Weight::Medium,
        ..Font::with_name("Inter")
    }
}

// Use the same leading color as the player's Play button, lifted for
// a small mark on black. Keep the hue of custom palettes.
fn lead() -> Color {
    let mut color = Seed::from(ferrex_player_kit::palette().second);
    color.light = color.light.max(78.);
    let [r, g, b] = color.color().0;
    Color::from_rgb8(r, g, b)
}

struct Play(Color);

impl canvas::Program<DomainMessage> for Play {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let point =
            |x, y| iced::Point::new(bounds.width * x, bounds.height * y);
        frame.fill(
            &canvas::Path::new(|path| {
                path.move_to(point(0.16, 0.08));
                path.line_to(point(0.88, 0.5));
                path.line_to(point(0.16, 0.92));
                path.close();
            }),
            self.0,
        );
        vec![frame.into_geometry()]
    }
}

fn sign(icon: Icon, size: f32, ink: Color) -> Face {
    if matches!(icon, Icon::Play) {
        canvas(Play(ink)).width(size).height(size).into()
    } else {
        icon_text_with_size(icon, size).color(ink).into()
    }
}

fn ground(color: Color) -> Face {
    container(Space::new())
        .width(Fill)
        .height(Fill)
        .style(move |_| color.into())
        .into()
}

fn at(x: f32, y: f32, what: impl Into<Face>) -> Face {
    container(what.into())
        .width(Fill)
        .height(Fill)
        .padding(Padding {
            left: x.max(0.),
            top: y.max(0.),
            ..Padding::ZERO
        })
        .into()
}

fn key(
    label: &str,
    icon: Icon,
    message: DomainMessage,
    focused: bool,
    s: f32,
) -> Face {
    control(label, icon, message, focused, s, false)
}

fn control(
    label: &str,
    icon: Icon,
    message: DomainMessage,
    focused: bool,
    s: f32,
    quiet: bool,
) -> Face {
    let ink = if focused { word::text() } else { word::soft() };
    let mut content = row![sign(
        icon,
        18. * s,
        if focused || quiet || matches!(icon, Icon::Check) {
            lead()
        } else {
            ink
        }
    )]
    .align_y(Alignment::Center)
    .spacing(10. * s);
    if !label.is_empty() {
        content = content.push(
            text(label.to_owned())
                .size(17. * s)
                .font(medium())
                .color(ink),
        );
    }
    button(container(content).center_y(26. * s))
        .padding([11. * s, if label.is_empty() { 14. * s } else { 18. * s }])
        .on_press(message)
        .style(move |_, status| {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: if quiet && !hot && !focused {
                    None
                } else {
                    Some(
                        if hot {
                            tone::hover()
                        } else {
                            tone::raised().scale_alpha(0.9)
                        }
                        .into(),
                    )
                },
                border: Border {
                    radius: (12. * s).into(),
                    width: if focused || hot { 2. } else { 0. },
                    color: lead(),
                },
                ..Default::default()
            }
        })
        .into()
}

fn plain_button(content: Face, message: DomainMessage) -> Face {
    button(content)
        .padding(0)
        .on_press(message)
        .style(|_, _| button::Style::default())
        .into()
}

fn shot(handle: &Handle, w: f32, h: f32) -> Face {
    image(handle.clone())
        .width(w)
        .height(h)
        .content_fit(ContentFit::Contain)
        .into()
}

#[derive(Debug)]
struct Layout {
    size: Size,
    s: f32,
    stacked: bool,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    caption: f32,
}

impl Layout {
    fn new(size: Size, scale: f32, single: bool) -> Self {
        let width = size.width.max(1.);
        let height = size.height.max(1.);
        let stacked = !single && width < 1.07 * height;
        let s = ((width / 1366.).min(height / 768.).clamp(0.83, 1.5) * scale)
            .min((width / 390.).clamp(0.7, 2.))
            .min((height / 400.).clamp(0.65, 2.));
        let caption = (if stacked {
            66.
        } else if height < 500. {
            75.
        } else {
            92.
        }) * s;
        let head = 72. * s;
        let edge = (52. * s).min(width * 0.08);
        let max_w = if single {
            (width - edge * 2.).min(860. * s)
        } else if stacked {
            width
        } else {
            width / 2. - edge
        };
        let count = if stacked { 2. } else { 1. };
        let room = (height - head - 16. * s) / count - caption;
        let w = max_w.min(room * 16. / 9.).max(1.);
        let h = w * 9. / 16.;
        let x = (width - if stacked || single { w } else { w * 2. }) * 0.5;
        let y = ((height - (h + caption) * count)
            * if stacked { 0.58 } else { 0.59 })
        .max(head)
        .min((height - (h + caption) * count).max(0.));
        Self {
            size,
            s,
            stacked,
            x,
            y,
            w,
            h,
            caption,
        }
    }

    fn right(&self) -> (f32, f32) {
        if self.stacked {
            (self.x, self.y + self.h + self.caption)
        } else {
            (self.x + self.w, self.y)
        }
    }

    fn top(&self, end: &Ending) -> Face {
        let mut controls =
            row![].align_y(Alignment::Center).spacing(14. * self.s);
        if end.preparing() {
            controls = controls.push(key(
                "Stay here",
                Icon::Pause,
                end.act_msg(Action::Stay),
                end.focus == Action::Stay,
                self.s,
            ));
        }
        controls = controls.push(key(
            "Done",
            Icon::X,
            end.act_msg(Action::Done),
            end.focus == Action::Done,
            self.s,
        ));
        container(controls)
            .padding([
                self.s * if self.stacked { 14. } else { 27. },
                self.s * if self.stacked { 16. } else { 42. },
            ])
            .align_right(Fill)
            .into()
    }

    fn side(&self, end: &Ending, old: bool) -> Face {
        let s = self.s;
        let action = if old { Action::Replay } else { Action::Forward };
        let selected = end.focus == action;
        let waiting = !old && end.preparing();
        let picture = if old {
            end.picture().map(|m| &m.image)
        } else {
            end.frozen.as_ref().and_then(|f| f.image.as_ref())
        };
        let next = end
            .next
            .as_ref()
            .expect("a pair needs a known next episode");
        let bg = if let Some(handle) = picture {
            shot(handle, self.w, self.h)
        } else {
            let number = next.card();
            let mut size = (self.w * 0.082).min(52. * s);
            size *= ((self.w * 0.86) / label_width(&number, size, medium()))
                .min(1.);
            container(
                text(number).size(size).color(word::text()).font(medium()),
            )
            .center_x(self.w)
            .center_y(self.h)
            .style(|_| tone::well().into())
            .into()
        };
        let mut surface = Stack::new().push(bg).width(self.w).height(self.h);
        if !selected && !waiting {
            surface = surface.push(ground(Color::BLACK.scale_alpha(0.23)));
        }
        if selected && !waiting {
            surface = surface.push(
                container(
                    container(Space::new())
                        .width(Fill)
                        .height(3. * s)
                        .style(|_| lead().into()),
                )
                .align_bottom(Fill),
            );
        }
        let inset = if self.stacked {
            53. * s
        } else {
            (28. * s).min(self.w * 0.07)
        };
        let icon_w = 33. * s;
        let trailing = if self.stacked
            && old
            && end.selected + 1 < end.previous.pictures.len()
        {
            60. * s
        } else {
            8. * s
        };
        let available = (self.w - inset - icon_w - trailing).max(1.);
        let small = 15. * s;
        let mut duration = None;
        let (icon, verb, credit) = if old {
            let m = end
                .picture()
                .expect("the left side requires an observed moment");
            let name = if end.selected + 1 == end.previous.pictures.len()
                && end.previous.duration.is_none_or(|duration| {
                    duration.saturating_sub(m.end)
                        <= (duration / 4).clamp(
                            Duration::from_secs(6),
                            Duration::from_secs(180),
                        )
                }) {
                "Replay ending"
            } else {
                "Replay moment"
            };
            duration =
                Some(format!("{} s", m.length().as_secs_f32().round() as u64));
            let short = end.previous.episode.map_or_else(
                || "Episode".into(),
                |n| {
                    if next.rollover {
                        n.short()
                    } else {
                        format!("E{}", n.episode)
                    }
                },
            );
            let at = clock(m.start);
            let space = available
                - label_width(
                    &format!("{short}  ·    ·  {at}"),
                    small,
                    Font::with_name("Inter"),
                );
            let credit = if space < 104. * s {
                format!("{short}  ·  {at}")
            } else {
                format!(
                    "{short}  ·  {}  ·  {at}",
                    elide_label(
                        &end.previous.name,
                        space,
                        small,
                        Font::with_name("Inter")
                    )
                )
            };
            (Icon::RotateCcw, name.to_owned(), credit)
        } else if let Some(frozen) = &end.frozen {
            (
                Icon::Play,
                format!("Resume {}", next.spoken()),
                format!("Paused at {}", clock(frozen.at)),
            )
        } else if waiting {
            (
                Icon::Hourglass,
                format!("Opening {}…", next.spoken()),
                String::new(),
            )
        } else {
            let context = if next.rollover {
                "Next season".to_owned()
            } else {
                end.previous.series.clone().unwrap_or_default()
            };
            (Icon::Play, "Play next episode".into(), context)
        };
        let ink = if selected || waiting {
            word::text()
        } else {
            word::soft()
        };
        let size = (if self.stacked { 18. } else { 21. } * s)
            .min((available / 10.).max(11.));
        let glyph = sign(icon, size, if selected { lead() } else { ink });
        let mut primary = row![
            text(elide_label(
                &verb,
                available - if duration.is_some() { 44. * s } else { 0. },
                size,
                medium()
            ))
            .size(size)
            .font(medium())
            .color(ink)
        ]
        .align_y(Alignment::Center)
        .spacing(12. * s);
        if let Some(duration) = duration {
            primary =
                primary.push(text(duration).size(16. * s).color(word::soft()));
        }
        let mut lines = column![primary].spacing(4. * s);
        if !credit.is_empty() {
            lines = lines.push(
                text(elide_label(
                    &credit,
                    available,
                    small,
                    Font::with_name("Inter"),
                ))
                .size(small)
                .color(word::dim_lit()),
            );
        }
        let caption = row![
            Space::new().width(inset),
            container(glyph).width(icon_w),
            lines
        ]
        .align_y(Alignment::Start)
        .width(self.w);
        let content =
            column![surface, container(caption).center_y(self.caption)];
        if waiting {
            return content.into();
        }
        let id = end.id;
        mouse_area(plain_button(content.into(), end.act_msg(action)))
            .on_move(move |_| msg(id, Event::Hover(action)))
            .into()
    }

    fn pair(&self, end: &Ending) -> Face {
        let (x, y) = self.right();
        let mut canvas = Stack::new()
            .push(ground(Color::BLACK))
            .push(at(self.x, self.y, self.side(end, true)))
            .push(at(x, y, self.side(end, false)));
        if let Some(index) = end.selected.checked_sub(1) {
            let earlier = &end.previous.pictures[index];
            let width = if self.stacked {
                self.caption * 0.80
            } else {
                self.x.min(self.s * 56.)
            };
            let height = if self.stacked { self.caption } else { self.h };
            let mut arrow = Stack::new().push(ground(Color::BLACK));
            if !self.stacked {
                arrow = arrow
                    .push(
                        image(earlier.image.clone())
                            .content_fit(ContentFit::Cover)
                            .width(width)
                            .height(height),
                    )
                    .push(ground(Color::BLACK.scale_alpha(0.64)));
            }
            let content = arrow
                .push(
                    container(
                        icon_text_with_size(Icon::ChevronLeft, 24. * self.s)
                            .color(Color::WHITE),
                    )
                    .center(Fill),
                )
                .width(width)
                .height(height);
            canvas = canvas.push(at(
                self.x - width - 2.,
                self.y + if self.stacked { self.h } else { 0. },
                plain_button(content.into(), end.act_msg(Action::Earlier)),
            ));
        }
        if end.selected + 1 < end.previous.pictures.len() {
            let x = self.x + self.w - 56. * self.s;
            let y = self.y
                + if self.stacked {
                    self.h + 8. * self.s
                } else {
                    (self.h - 48. * self.s) / 2.
                };
            canvas = canvas.push(at(
                x,
                y,
                key(
                    "",
                    Icon::ChevronRight,
                    end.act_msg(Action::Later),
                    false,
                    self.s,
                ),
            ));
        }
        canvas.push(self.top(end)).into()
    }

    fn choices(&self, end: &Ending) -> Face {
        let s = self.s;
        let max_width = self.size.width - 32. * s;
        let mut actions = row![].spacing(12. * s).align_y(Alignment::Center);
        if end.single() && end.has_replay() {
            actions = actions.push(control(
                "Look back",
                Icon::RotateCcw,
                end.act_msg(Action::Look),
                end.focus == Action::Look,
                s,
                true,
            ));
        }
        actions = actions.push(key(
            "Done",
            Icon::Check,
            end.act_msg(Action::Done),
            end.focus == Action::Done,
            s,
        ));
        let primary = if end.single() {
            control(
                "Play again",
                Icon::Play,
                end.act_msg(Action::Again),
                end.focus == Action::Again,
                s,
                true,
            )
        } else if end.preparing() {
            key(
                "Stay here",
                Icon::Pause,
                end.act_msg(Action::Stay),
                end.focus == Action::Stay,
                s,
            )
        } else {
            let (label, icon) = if end.unknown {
                ("Retry".into(), Icon::RotateCcw)
            } else if let Some(next) =
                end.next.as_ref().filter(|_| end.frozen.is_some())
            {
                (format!("Resume {}", next.spoken()), Icon::Play)
            } else {
                ("Play next episode".to_owned(), Icon::Play)
            };
            key(
                &label,
                icon,
                end.act_msg(Action::Forward),
                end.focus == Action::Forward,
                s,
            )
        };
        let small = max_width < 450. * s;
        let buttons: Face = if small {
            column![actions, primary]
                .align_x(Alignment::Center)
                .spacing(12. * s)
                .into()
        } else {
            actions.push(primary).into()
        };
        let label = if !end.single() {
            if end.unknown {
                if end.preparing() {
                    "Finding the next episode…".into()
                } else {
                    "Couldn’t load the next episode".into()
                }
            } else if let Some(frozen) = &end.frozen {
                let time = clock(frozen.at);
                end.next.as_ref().map_or_else(
                    || format!("Paused at {time}"),
                    |next| format!("{}  ·  Paused at {time}", next.card()),
                )
            } else if let Some(next) = &end.next {
                if end.preparing() {
                    format!("Opening {}…", next.spoken())
                } else {
                    format!("Next  ·  {}", next.card())
                }
            } else {
                String::new()
            }
        } else if let Some(label) = end.last {
            let mut context = Vec::new();
            if let Some(series) = &end.previous.series {
                context.push(elide_label(
                    series,
                    (max_width - 228. * s).max(48. * s),
                    18. * s,
                    Font::with_name("Inter"),
                ));
            }
            if let Some(number) = end.previous.episode {
                context.push(number.short());
            }
            context.push(label.into());
            context.join("  ·  ")
        } else {
            String::new()
        };
        let size = 29. * s;
        let title = if !end.single()
            && let Some(previous) = end.previous.episode
        {
            format!("{}  ·  {}", previous.short(), end.previous.name)
        } else {
            end.previous.name.clone()
        };
        let mut body = column![
            text(elide_label(&title, max_width, size, medium()))
                .size(size)
                .font(medium())
                .color(word::text())
        ]
        .spacing(16. * s)
        .align_x(Alignment::Center);
        if !label.is_empty() {
            body = body.push(text(label).size(18. * s).color(word::soft()));
        }
        body = body.push(Space::new().height(2. * s)).push(buttons);
        container(body)
            .center_x(Fill)
            .align_bottom(Fill)
            .padding(Padding {
                bottom: self.size.height * 0.12,
                ..Padding::ZERO
            })
            .style(|_| Color::BLACK.into())
            .into()
    }

    fn looking(&self, end: &Ending) -> Face {
        let Some(moment) = end.picture() else {
            return self.choices(end);
        };
        let s = self.s;
        let move_button = |icon, action, enabled| -> Face {
            if enabled {
                key("", icon, end.act_msg(action), false, s)
            } else {
                container(icon_text_with_size(icon, 18. * s).color(word::dim()))
                    .center_x(46. * s)
                    .center_y(48. * s)
                    .into()
            }
        };
        let actions = row![
            move_button(Icon::ChevronLeft, Action::Earlier, end.selected > 0),
            key(
                &format!("Replay   {}", clock(moment.start)),
                Icon::RotateCcw,
                end.act_msg(Action::Replay),
                end.focus == Action::Replay,
                s
            ),
            move_button(
                Icon::ChevronRight,
                Action::Later,
                end.selected + 1 < end.previous.pictures.len()
            )
        ]
        .spacing(3. * s)
        .align_y(Alignment::Center);
        let done = key(
            "Done",
            Icon::Check,
            end.act_msg(Action::Done),
            end.focus == Action::Done,
            s,
        );
        let mut caption = row![].align_y(Alignment::Center).spacing(16. * s);
        if self.w > 600. * s {
            let name = elide_label(
                &end.previous.name,
                self.w - 460. * s,
                25. * s,
                medium(),
            );
            caption = caption.push(
                text(name)
                    .size(25. * s)
                    .font(medium())
                    .color(word::text())
                    .width(Fill),
            );
        }
        caption = caption.push(actions);
        let compact = self.w < 420. * s;
        if !compact {
            caption = caption.push(done);
        }
        let mut stack = Stack::new().push(ground(Color::BLACK)).push(at(
            self.x,
            self.y,
            column![
                plain_button(
                    shot(&moment.image, self.w, self.h),
                    end.act_msg(Action::Replay)
                ),
                container(caption).center_x(self.w).center_y(self.caption)
            ],
        ));
        if compact {
            stack = stack.push(self.top(end));
        }
        stack.into()
    }

    fn paint(&self, end: &Ending, now: Instant, reduced: bool) -> Face {
        let id = end.id;
        let wake = move |_| msg(id, Event::Act(Action::Wake));
        if now < end.reveal {
            return mouse_area(ground(Color::BLACK))
                .on_press(end.act_msg(Action::Wake))
                .into();
        }
        if end.asleep(now) {
            return mouse_area(ground(Color::BLACK))
                .on_move(wake)
                .on_press(end.act_msg(Action::Wake))
                .into();
        }
        let mut result = Stack::new().push(if end.phase == Phase::Looking {
            self.looking(end)
        } else if end.single() || !end.has_replay() {
            self.choices(end)
        } else {
            self.pair(end)
        });
        if let Some(error) = end.error {
            result = result.push(
                container(text(error).size(16. * self.s).color(word::soft()))
                    .padding(14. * self.s)
                    .center_x(Fill)
                    .align_bottom(Fill),
            );
        }
        if !reduced {
            let ramp = |d: Duration| {
                (d.as_secs_f32() / TRANSITION.as_secs_f32()).clamp(0., 1.)
            };
            let age = ramp(now.saturating_duration_since(end.since));
            let arriving = ramp(now.saturating_duration_since(end.reveal));
            let rest = end
                .dim_at()
                .saturating_sub(now.saturating_duration_since(end.touched));
            let opacity = if end.phase == Phase::Releasing {
                1. - age
            } else if end.preparing() {
                arriving
            } else {
                arriving.min(ramp(rest))
            };
            if opacity < 1. {
                result =
                    result.push(ground(Color::BLACK.scale_alpha(1. - opacity)));
            }
            if age < 1.
                && end.has_replay()
                && matches!(end.phase, Phase::Held | Phase::Releasing)
                && let Some(frozen) = &end.frozen
                && let Some(handle) = &frozen.image
            {
                let travel = if end.phase == Phase::Releasing {
                    1. - age
                } else {
                    age
                };
                let t = travel * travel * (3. - 2. * travel);
                let (x, y) = self.right();
                let w = self.size.width + (self.w - self.size.width) * t;
                let h = self.size.height + (self.h - self.size.height) * t;
                result = result.push(at(x * t, y * t, shot(handle, w, h)));
            }
        }
        mouse_area(result).on_move(wake).into()
    }
}

fn hints_allowed(state: &State) -> bool {
    let p = &state.domains.player.state;
    controls_available(state)
        && !p.show_diagnostics
        && !crate::domains::ui::messages::subscriptions::covered(state)
        && !crate::domains::ui::channels::player_recovery_visible(state)
        && !state.domains.search.state.presentation.is_open()
        && (state.cut.end.is_some() || input::stop_message(state).is_some())
}

// On desktop this row moves with the seek bar. Only the fleeting shortcut
// and the TV player's independently measured transport use the overlay.
pub(crate) fn controls_row(state: &State, size: Size) -> Option<Face> {
    (state.domains.player.state.controls
        && !modal(state)
        && hints_allowed(state))
    .then(|| {
        hint(
            state,
            size,
            state.domains.ui.state.size_provider.scale,
            Instant::now(),
        )
    })
}

fn hint(state: &State, size: Size, scale: f32, now: Instant) -> Face {
    let s = scale
        .clamp(0.82, 1.6)
        .min((size.width / 460.).clamp(0.68, 1.6));
    let p = &state.domains.player.state;
    let controls = p.controls;
    let focus = state.cut.action_focus;
    // The two actions share a row with the video. Reserve room for the
    // thumbnail, both labels, the gap and the outside margins before
    // showing the longer versions. A full stop label wins when alone.
    let compact = size.width < 752. * s;
    let mut actions = row![].align_y(Alignment::Center).spacing(12. * s);
    if let Some(end) = &state.cut.end
        && let Some(next) = &end.next
    {
        let transient = now.saturating_duration_since(end.since) < OFFER
            && !p.subtitles_enabled
            && p.cues.prompt.is_none()
            && p.cues.undo.is_none()
            && p.track_notification.is_none()
            && !p.story.pause.visible(controls)
            && p.new_film_note().is_none()
            && p.playback_snapshot().is_some_and(|s| {
                s.tracks.selected_subtitle.is_none()
                    && !in_marker(state, s.position)
            });
        if controls || transient {
            let episode = end.previous.episode.map_or_else(
                || "the previous episode".to_owned(),
                |n| {
                    if next.rollover {
                        n.short()
                    } else {
                        format!("episode {}", n.episode)
                    }
                },
            );
            let label = if compact && controls {
                "Previous ending".into()
            } else {
                format!("Back to {episode}’s ending")
            };
            let mut content = row![
                icon_text_with_size(Icon::ChevronLeft, 20. * s).color(lead())
            ]
            .spacing(12. * s)
            .align_y(Alignment::Center);
            if !compact && let Some(moment) = end.previous.pictures.last() {
                content = content.push(shot(&moment.image, 88. * s, 50. * s));
            }
            let detail = format!("Pause {} here", next.spoken());
            let sub = if p.playback_snapshot().is_some_and(|s| s.is_paused()) {
                "Keep this frame paused".into()
            } else {
                detail
            };
            let mut words = column![
                text(label).size(16. * s).font(medium()).color(Color::WHITE)
            ]
            .spacing(2. * s);
            if !compact || !controls {
                words = words.push(text(sub).size(13. * s).color(word::soft()));
            }
            content = content.push(words);
            let focused = focus == Some(Action::Return);
            actions = actions.push(
                button(content)
                    .padding([10. * s, 14. * s])
                    .on_press(end.act_msg(Action::Return))
                    .style(move |_, status| {
                        let hot = focused
                            || matches!(
                                status,
                                button::Status::Hovered
                                    | button::Status::Pressed
                            );
                        button::Style {
                            background: Some(
                                tone::well().scale_alpha(0.93).into(),
                            ),
                            border: Border {
                                radius: (12. * s).into(),
                                width: if hot { 2. } else { 1. },
                                color: if hot {
                                    lead()
                                } else {
                                    tone::seam_strong()
                                },
                            },
                            ..Default::default()
                        }
                    }),
            );
        }
    }
    if controls && let Some(toggle) = input::stop_message(state) {
        let stop = state.cut.watch.as_ref().is_some_and(|w| w.stop);
        actions = actions.push(key(
            if compact && (state.cut.end.is_some() || size.width < 310. * s) {
                "Stop after this"
            } else {
                "Stop after this episode"
            },
            if stop { Icon::Check } else { Icon::CircleStop },
            toggle,
            focus == Some(Action::StopOnce),
            s,
        ));
    }
    let bottom = if !controls {
        42. * s
    } else if state.interface_mode.is_tenfoot() {
        let height = crate::domains::ui::views::tenfoot::player_overlay::transport_height(
                size.width, state.domains.ui.state.size_provider.scale);
        (height + 12. * s).min((size.height - 72. * s).max(0.))
    } else {
        let height = if compact || state.cut.end.is_none() {
            48.
        } else {
            70.
        };
        return container(actions)
            .center_y(height * s)
            .padding(Padding::ZERO.left(36. * s))
            .into();
    };
    container(actions)
        .align_bottom(Fill)
        .padding(Padding {
            bottom,
            left: 36. * s,
            ..Padding::ZERO
        })
        .into()
}

fn replay_controls(
    end: &Ending,
    state: Option<(f32, bool, bool)>,
    scale: f32,
    size: Size,
) -> Face {
    let scale = scale
        .clamp(0.82, 1.6)
        .min((size.width / 440.).max(0.72))
        .min((size.height / 220.).max(0.72));
    let above = state.is_some_and(|(_, _, captions)| captions);
    let compact = above && size.width < 650. * scale;
    let inset = if compact { 14. } else { 26. } * scale;
    let back = key(
        if compact {
            "Back"
        } else {
            "Back to end screen"
        },
        Icon::ArrowLeft,
        end.act_msg(Action::Back),
        false,
        scale,
    );
    let status: Face = if let Some((fraction, paused, _)) = state {
        let width = if compact { 68. } else { 96. } * scale;
        let meter = Stack::new()
            .push(ground(tone::seam_strong()))
            .push(
                container(Space::new())
                    .width(width * fraction)
                    .height(Fill)
                    .style(|_| lead().into()),
            )
            .width(width)
            .height(3. * scale);
        let (label, icon) = if paused {
            (if compact { "Resume" } else { "Resume replay" }, Icon::Play)
        } else {
            (if compact { "Pause" } else { "Pause replay" }, Icon::Pause)
        };
        row![
            control(
                label,
                icon,
                end.act_msg(Action::Activate),
                false,
                scale,
                true
            ),
            meter
        ]
        .spacing(4. * scale)
        .align_y(Alignment::Center)
        .into()
    } else {
        text("Opening replay…")
            .color(word::text())
            .size(16. * scale)
            .into()
    };
    let status = container(status)
        .padding([10. * scale, 14. * scale])
        .style(|_| tone::well().scale_alpha(0.86).into());

    // Leave the lower part of the picture clear when subtitles are on.
    let status = container(status).padding(inset);
    let status = if above {
        status.align_right(Fill)
    } else {
        status.align_bottom(Fill)
    };
    Stack::new()
        .width(Fill)
        .height(Fill)
        .push(container(back).padding(inset))
        .push(status)
        .into()
}

pub(crate) fn overlay<'a>(
    state: &'a State,
    window: Option<iced::window::Id>,
    base: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    let p = &state.domains.player.state;
    let tenfoot = state.interface_mode.is_tenfoot();
    let scale = state.domains.ui.state.size_provider.scale
        * if tenfoot { 1.24 } else { 1. };
    let now = Instant::now();
    let Some(end) = state.cut.end.as_ref().filter(|_| modal(state)) else {
        if (p.controls && !tenfoot)
            || !hints_allowed(state)
            || (!p.controls
                && state.cut.end.as_ref().is_none_or(|e| {
                    now.saturating_duration_since(e.since) >= OFFER
                }))
        {
            return base;
        }
        return Stack::new()
            .push(base)
            .push(responsive(move |size| hint(state, size, scale, now)))
            .into();
    };
    if end.phase == Phase::Freezing
        || (end.phase == Phase::Held
            && end.frozen.as_ref().is_some_and(|f| !f.settled)
            && now.saturating_duration_since(end.since)
                < Duration::from_millis(200))
    {
        return p
            .playback_widget(window)
            .map(|video| video.map(DomainMessage::Player))
            .unwrap_or(base);
    }
    if let Some(clip) = &end.clip {
        let active = matches!(clip, Clip::Playing(_));
        let mut layers = Stack::new();
        if let Some(video) = p.playback_widget(window).filter(|_| active) {
            layers = layers.push(video.map(DomainMessage::Player));
        } else {
            layers = layers.push(ground(Color::BLACK));
        }
        let clock = if let Clip::Playing(replay) = clip {
            replay
                .snapshot(p)
                .filter(|s| !s.is_paused() || replay.paused_by_viewer())
                .and_then(|s| {
                    let length = s
                        .duration
                        .or_else(|| end.picture().map(Moment::length))?;
                    (s.last_position_sequence.is_some() && !length.is_zero())
                        .then(|| {
                            (
                                (s.position.as_secs_f32()
                                    / length.as_secs_f32())
                                .clamp(0., 1.),
                                s.is_paused(),
                                s.tracks.selected_subtitle.is_some(),
                            )
                        })
                })
        } else {
            None
        };
        return layers
            .push(responsive(move |size| {
                replay_controls(end, clock, scale, size)
            }))
            .into();
    }
    let reduced = state.domains.settings.display.reduce_poster_motion;
    let surface = responsive(move |size| {
        Layout::new(size, scale, end.phase == Phase::Looking)
            .paint(end, now, reduced)
    });
    if let Some(video) = p.playback_widget(window).filter(|_| window.is_some())
    {
        Stack::new()
            .push(video.map(DomainMessage::Player))
            .push(opaque(surface))
            .into()
    } else {
        surface.into()
    }
}
