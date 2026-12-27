use crate::{
    domains::ui::{
        menu::{MenuAppearance, MenuButton, PosterMenuMessage},
        messages::UiMessage,
    },
    infra::constants::{
        layout::poster::{
            CONNECTIONS_SIGN, MENU_SIGN, PLAY_BUTTON_SIDE, SIGN_REACH,
        },
        menu::DOUBLE_CLICK,
    },
    infra::shader_widgets::poster::{
        PosterFace, PosterInstanceKey,
        animation::{AnimatedPosterBounds, PosterAnimationType},
        ensure_batch_registration,
        primitive::PosterPrimitive,
        render_pipeline::poster_position_and_size,
        state::PosterState,
    },
};

use ferrex_player_kit::picture;
use iced::{
    Color, Event, Point, Rectangle, Size,
    advanced::mouse,
    widget::{image::Handle, shader::Program},
};

use std::time::Instant;

/// A shader program for rendering poster images
#[derive(Debug, Clone)]
pub struct PosterProgram {
    pub id: u64,
    pub menu_target: Option<PosterInstanceKey>,
    pub handle: Handle,
    /// How round it is. Without a radius it follows its size, as every cover.
    pub radius: Option<f32>,
    pub animation: PosterAnimationType,
    pub load_time: Option<Instant>,
    pub opacity: f32,
    pub theme_color: Color,
    pub bounds: Option<AnimatedPosterBounds>,
    pub is_hovered: bool,
    pub hover_scale_enabled: bool,
    pub progress: Option<f32>,
    pub progress_color: Color,
    pub rotation_y: Option<f32>,
    pub on_play: Option<UiMessage>,
    pub on_click: Option<UiMessage>,
    pub face: PosterFace,
    pub(crate) menu: MenuAppearance,
    /// Title text to render below the poster
    pub title: Option<String>,
    /// Meta text (e.g., year) to render below the title
    pub meta: Option<String>,
}

/// Whether a position, as [`poster_hit_position`] gives it, lies on the square
/// around the sign that plays. The square is measured in heights of the
/// poster, so its width depends on the poster's shape.
fn on_play_button(
    position: Point,
    bounds: Rectangle,
    animated_bounds: Option<&AnimatedPosterBounds>,
) -> bool {
    let (_, [width, height]) =
        poster_position_and_size(&bounds, animated_bounds);
    let half = PLAY_BUTTON_SIDE / 2.0;
    (position.x - 0.5).abs() * width / height <= half
        && (position.y - 0.5).abs() <= half
}

/// Hit targets belong to the visible card, excluding reserved effects/text.
/// Use the same base geometry as the GPU instance rather than widget layout.
pub(super) fn poster_hit_position(
    bounds: Rectangle,
    animated_bounds: Option<&AnimatedPosterBounds>,
    cursor: Point,
) -> Option<Point> {
    let (position, size) = poster_position_and_size(&bounds, animated_bounds);
    let poster = Rectangle {
        x: position[0],
        y: position[1],
        width: size[0],
        height: size[1],
    };
    (poster.width > 0.0 && poster.height > 0.0 && poster.contains(cursor)).then(
        || {
            Point::new(
                (cursor.x - poster.x) / poster.width,
                (cursor.y - poster.y) / poster.height,
            )
        },
    )
}

impl PosterProgram {
    /// Whether the front has the signs that turn it to the menu on its back.
    fn shows_connections(&self) -> bool {
        self.menu.connections_hint
            && !self.menu.controller
            && self.menu_target.is_some()
    }

    /// The command under a point. A sign on the front stands for the one that
    /// the menu begins with after a press on it.
    fn hit(&self, point: Point) -> Option<MenuButton> {
        if self.face == PosterFace::Back {
            return MenuButton::from_position(point.y)
                .filter(|b| self.menu.unavailable.allows(*b));
        }
        if !self.shows_connections() || !self.is_hovered {
            return None;
        }
        [
            (CONNECTIONS_SIGN, MenuButton::Connections),
            (MENU_SIGN, MenuButton::Play),
        ]
        .into_iter()
        .find(|([x, y], _)| {
            (point.x - x).abs() <= SIGN_REACH[0]
                && (point.y - y).abs() <= SIGN_REACH[1]
        })
        .map(|(_, command)| command)
    }

    /// Turns a poster that shows its menu back to its front.
    fn close(&self) -> Option<iced::widget::Action<UiMessage>> {
        let open = self.face == PosterFace::Back && !self.menu.controller;
        let target = self.menu_target.clone().filter(|_| open)?;
        Some(iced::widget::Action::publish(UiMessage::PosterMenu(
            PosterMenuMessage::Close(target),
        )))
    }
}

impl Program<UiMessage> for PosterProgram {
    type State = PosterState;
    type Primitive = PosterPrimitive;

    #[cfg_attr(
        any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ),
        profiling::function
    )]
    fn draw(
        &self,
        state: &Self::State,
        _cursor: mouse::Cursor,
        bounds: Rectangle,
    ) -> Self::Primitive {
        ensure_batch_registration();

        // Use mouse position from state instead of cursor
        let mouse_position = state.mouse_position;
        let radius = self.radius.unwrap_or_else(|| {
            let (_, [width, height]) =
                poster_position_and_size(&bounds, self.bounds.as_ref());
            picture::corner(Size::new(width, height))
        });

        /*
        log::trace!(
            "RoundedImageProgram::draw called - state hover: {}, mouse_pos: {:?}",
            state.is_hovered,
            mouse_position
        ); */

        PosterPrimitive {
            id: self.id,
            handle: self.handle.clone(),
            artwork: [0.0; 4],
            radius,
            animation: self.animation,
            load_time: self.load_time,
            opacity: self.opacity,
            theme_color: self.theme_color,
            animated_bounds: self.bounds,
            is_hovered: self.is_hovered,
            hover_scale_enabled: self.hover_scale_enabled,
            mouse_position,
            progress: self.progress,
            progress_color: self.progress_color,
            rotation_override: self.rotation_y,
            face: self.face,
            menu: MenuAppearance {
                pressed: state.pressed_action,
                connections_hint: self.shows_connections(),
                ..self.menu
            },
            title: self.title.clone(),
            meta: self.meta.clone(),
        }
    }

    #[cfg_attr(
        any(
            feature = "profile-with-puffin",
            feature = "profile-with-tracy",
            feature = "profile-with-tracing"
        ),
        profiling::function
    )]
    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<iced::widget::Action<UiMessage>> {
        if let Event::Mouse(mouse_event) = event {
            //log::info!("Shader widget received mouse event: {:?}", mouse_event);

            match mouse_event {
                mouse::Event::CursorMoved { .. } => {
                    // Check if cursor position is available
                    if let Some(position) = cursor.position() {
                        if bounds.contains(position) {
                            // Convert to relative position within widget
                            let relative_pos = Point::new(
                                position.x - bounds.x,
                                position.y - bounds.y,
                            );

                            state.mouse_position = Some(relative_pos);
                            state.is_hovered = true;

                            // Always request redraw when mouse state changes
                            return Some(iced::widget::Action::request_redraw());
                        } else {
                            // Mouse outside widget bounds
                            let was_hovered = state.is_hovered;
                            state.mouse_position = None;
                            state.is_hovered = false;

                            // Request redraw if state changed
                            if was_hovered {
                                return Some(
                                    iced::widget::Action::request_redraw(),
                                );
                            }
                        }
                    } else {
                        // No cursor position available (cursor left window)
                        // Clear any stale mouse state
                        if state.is_hovered || state.mouse_position.is_some() {
                            state.mouse_position = None;
                            state.is_hovered = false;
                            return Some(iced::widget::Action::request_redraw());
                        }
                    }
                }
                mouse::Event::ButtonPressed(mouse::Button::Left) => {
                    // Effect padding and title/meta are not action targets.
                    state.pressed_inside = false;
                    state.pressed_action = None;
                    let Some(normalized) = cursor.position().and_then(|at| {
                        poster_hit_position(bounds, self.bounds.as_ref(), at)
                    }) else {
                        return self.close();
                    };
                    if self.face == PosterFace::Back
                        && state
                            .turned_at
                            .is_some_and(|at| at.elapsed() < DOUBLE_CLICK)
                    {
                        return Some(iced::widget::Action::capture());
                    }
                    if !self.menu.controller {
                        state.pressed_action = self.hit(normalized);
                    }

                    // Verify state mouse position matches current cursor position
                    // This handles cases where the app lost/regained focus
                    if let Some(cursor_pos) = cursor.position() {
                        let current_relative = Point::new(
                            cursor_pos.x - bounds.x,
                            cursor_pos.y - bounds.y,
                        );

                        // Update state if mouse position is stale
                        if let Some(old_pos) = state.mouse_position {
                            let delta = old_pos - current_relative;
                            let distance =
                                (delta.x * delta.x + delta.y * delta.y).sqrt();
                            if distance > 1.0 {
                                state.mouse_position = Some(current_relative);
                            }
                        } else {
                            state.mouse_position = Some(current_relative);
                        }
                    }

                    // Record that the primary button is pressed inside this widget.
                    // Actual click actions are handled on ButtonReleased to avoid
                    // cross-view \"click-through\" behavior.
                    state.pressed_inside = true;
                    if self.face == PosterFace::Back && !self.menu.controller {
                        return Some(iced::widget::Action::request_redraw());
                    }
                    // A collection opens a title wherever its card is pressed.
                    // Play and the signs keep a press to themselves.
                    let plays = self.on_play.is_some()
                        && on_play_button(
                            normalized,
                            bounds,
                            self.bounds.as_ref(),
                        );
                    if self.face == PosterFace::Front
                        && (plays || state.pressed_action.is_some())
                    {
                        return Some(iced::widget::Action::capture());
                    }
                }
                mouse::Event::ButtonReleased(mouse::Button::Left) => {
                    // Only treat as a click if the press began inside this widget.
                    if !state.pressed_inside {
                        return None;
                    }

                    // Reset pressed flag regardless of cursor location.
                    state.pressed_inside = false;

                    let pressed = state.pressed_action.take();
                    // Verify cursor position is available and still within bounds.
                    let cursor_pos = cursor.position()?;

                    let normalized = poster_hit_position(
                        bounds,
                        self.bounds.as_ref(),
                        cursor_pos,
                    )?;

                    // Update relative mouse position to the release location.
                    let current_relative = Point::new(
                        cursor_pos.x - bounds.x,
                        cursor_pos.y - bounds.y,
                    );
                    state.mouse_position = Some(current_relative);

                    let released = self.hit(normalized);
                    if !self.menu.controller && pressed != released {
                        return Some(iced::widget::Action::request_redraw());
                    }
                    // Handle click events based on mouse position
                    {
                        // Check if we're on the backface (menu mode)
                        if self.face == PosterFace::Back {
                            // Backface menu button click detection
                            if let Some(ref target) = self.menu_target
                                && MenuButton::in_x_bounds(normalized.x)
                                && let Some(button) =
                                    MenuButton::from_position(normalized.y)
                                && self.menu.unavailable.allows(button)
                            {
                                return Some(iced::widget::Action::publish(
                                    UiMessage::PosterMenu(
                                        PosterMenuMessage::ButtonClicked(
                                            target.clone(),
                                            button,
                                        ),
                                    ),
                                ));
                            }
                            // Click on backface but not on a button - do nothing or close menu
                            return None;
                        }

                        if let Some(command) = released
                            && let Some(key) = self.menu_target.clone()
                        {
                            let turn = match command {
                                MenuButton::Connections => {
                                    PosterMenuMessage::ShowConnections(key)
                                }
                                _ => PosterMenuMessage::Open(key),
                            };
                            state.turned_at = Some(Instant::now());
                            return Some(iced::widget::Action::publish(
                                UiMessage::PosterMenu(turn),
                            ));
                        }

                        // Front face button detection (existing logic)
                        if on_play_button(
                            normalized,
                            bounds,
                            self.bounds.as_ref(),
                        ) {
                            if let Some(on_play) = &self.on_play {
                                log::debug!("Play button clicked (release)!");
                                return Some(iced::widget::Action::publish(
                                    on_play.clone(),
                                ));
                            }
                        }
                        // Empty space - trigger on_click
                        else if let Some(on_click) = &self.on_click {
                            log::debug!("Empty space clicked (release)!");
                            return Some(iced::widget::Action::publish(
                                on_click.clone(),
                            ));
                        }
                    }
                }
                mouse::Event::ButtonPressed(mouse::Button::Right) => {
                    if let Some(ref target) = self.menu_target
                        && let Some(cursor_pos) = cursor.position()
                        && poster_hit_position(
                            bounds,
                            self.bounds.as_ref(),
                            cursor_pos,
                        )
                        .is_some()
                    {
                        state.right_pressed_inside = true;
                        return Some(iced::widget::Action::publish(
                            UiMessage::PosterMenu(PosterMenuMessage::Start(
                                target.clone(),
                            )),
                        ));
                    }
                }
                mouse::Event::ButtonReleased(mouse::Button::Right) => {
                    if state.right_pressed_inside {
                        state.right_pressed_inside = false;
                        if let Some(ref target) = self.menu_target {
                            return Some(iced::widget::Action::publish(
                                UiMessage::PosterMenu(PosterMenuMessage::End(
                                    target.clone(),
                                )),
                            ));
                        }
                    }
                }
                mouse::Event::CursorEntered => {
                    // Handle cursor entering the widget
                    if let Some(position) = cursor.position()
                        && bounds.contains(position)
                    {
                        let relative_pos = Point::new(
                            position.x - bounds.x,
                            position.y - bounds.y,
                        );
                        state.mouse_position = Some(relative_pos);
                        state.is_hovered = true;
                    }
                }
                mouse::Event::CursorLeft => {
                    // Clear mouse position when cursor leaves
                    state.mouse_position = None;
                    state.is_hovered = false;
                    state.pressed_inside = false;
                    state.pressed_action = None;
                    if state.right_pressed_inside {
                        state.right_pressed_inside = false;
                        if let Some(ref target) = self.menu_target {
                            return Some(iced::widget::Action::publish(
                                UiMessage::PosterMenu(PosterMenuMessage::End(
                                    target.clone(),
                                )),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(scale: f32) -> (PosterProgram, Rectangle, Point) {
        let mut animated = AnimatedPosterBounds::new(200.0, 300.0)
            .with_text_zone_height(100.0);
        animated.horizontal_padding = 20.0;
        animated.vertical_padding = 30.0;
        animated.ui_scale_factor = scale;
        let (width, height) = animated.layout_bounds();
        let bounds = Rectangle {
            x: 10.0,
            y: 50.0,
            width,
            height,
        };
        let (position, size) =
            poster_position_and_size(&bounds, Some(&animated));
        let save = Point::new(
            position[0] + size[0] * 0.5,
            position[1] + size[1] * 0.7,
        );
        let program = PosterProgram {
            id: 1,
            menu_target: Some(PosterInstanceKey::standalone(
                uuid::Uuid::from_u128(1),
            )),
            handle: Handle::from_rgba(1, 1, vec![255; 4]),
            radius: None,
            animation: PosterAnimationType::None,
            load_time: None,
            opacity: 1.0,
            theme_color: Color::WHITE,
            bounds: Some(animated),
            is_hovered: false,
            hover_scale_enabled: false,
            progress: None,
            progress_color: Color::WHITE,
            rotation_y: Some(std::f32::consts::PI),
            on_play: Some(UiMessage::NoOp),
            on_click: None,
            face: PosterFace::Back,
            menu: Default::default(),
            title: Some("Reserved title".into()),
            meta: None,
        };
        (program, bounds, save)
    }

    fn click(
        program: &PosterProgram,
        bounds: Rectangle,
        press: Point,
        release: Point,
    ) -> Option<UiMessage> {
        let mut state = PosterState::default();
        click_again(program, &mut state, bounds, press, release)
    }

    /// A click on a poster that remembers the ones before it.
    fn click_again(
        program: &PosterProgram,
        state: &mut PosterState,
        bounds: Rectangle,
        press: Point,
        release: Point,
    ) -> Option<UiMessage> {
        program.update(
            state,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(press),
        );
        program
            .update(
                state,
                &Event::Mouse(mouse::Event::ButtonReleased(
                    mouse::Button::Left,
                )),
                bounds,
                mouse::Cursor::Available(release),
            )
            .and_then(|action| action.into_inner().0)
    }

    /// What a press says before it is released, and whether the poster keeps
    /// it from what lies around.
    fn press(
        program: &PosterProgram,
        bounds: Rectangle,
        at: Point,
    ) -> (Option<UiMessage>, bool) {
        let left = mouse::Event::ButtonPressed(mouse::Button::Left);
        let action = program.update(
            &mut PosterState::default(),
            &Event::Mouse(left),
            bounds,
            mouse::Cursor::Available(at),
        );
        action.map_or((None, false), |action| {
            let (said, _, status) = action.into_inner();
            (said, status == iced::event::Status::Captured)
        })
    }

    #[test]
    fn a_poster_is_as_round_as_what_can_be_seen_of_it() {
        let corner = |width: f32, radius| {
            let (mut program, _, _) = fixture(1.0);
            let animated = AnimatedPosterBounds::new(width, width * 1.5);
            // The room for effects around it does not count.
            let (width, height) = animated.layout_bounds();
            let bounds = Rectangle::with_size(Size::new(width, height));
            program.bounds = Some(animated);
            program.radius = radius;
            let state = PosterState::default();
            program
                .draw(&state, mouse::Cursor::Unavailable, bounds)
                .radius
        };
        assert_eq!(corner(200.0, None), 6.0);
        assert_eq!(corner(300.0, None), 9.0);
        assert_eq!(corner(32.0, None), 3.0);
        assert_eq!(corner(200.0, Some(0.0)), 0.0);
    }

    #[test]
    fn poster_visible_save_row_dispatches_with_effect_and_text_reservations() {
        for scale in [1.0, 1.5] {
            let (program, bounds, save) = fixture(scale);
            // The old full-layout normalization hits disabled Watched here.
            assert_eq!(
                MenuButton::from_position((save.y - bounds.y) / bounds.height),
                Some(MenuButton::Watched)
            );
            assert!(matches!(click(&program, bounds, save, save),
                Some(UiMessage::PosterMenu(PosterMenuMessage::ButtonClicked(key, MenuButton::Save)))
                    if Some(&key) == program.menu_target.as_ref()));
        }
    }

    #[test]
    fn connections_corner_turns_only_the_hovered_desktop_poster() {
        let (mut program, bounds, _) = fixture(1.);
        program.face = PosterFace::Front;
        program.is_hovered = true;
        program.menu.connections_hint = true;
        let (origin, size) =
            poster_position_and_size(&bounds, program.bounds.as_ref());
        let corner =
            Point::new(origin[0] + size[0] * 0.85, origin[1] + size[1] * 0.15);
        let center =
            Point::new(origin[0] + size[0] * 0.5, origin[1] + size[1] * 0.5);
        assert!(matches!(click(&program, bounds, corner, corner),
            Some(UiMessage::PosterMenu(PosterMenuMessage::ShowConnections(key)))
            if Some(&key) == program.menu_target.as_ref()));
        assert!(click(&program, bounds, center, corner).is_none());
        assert!(click(&program, bounds, corner, center).is_none());
        assert!(matches!(
            click(&program, bounds, center, center),
            Some(UiMessage::NoOp)
        ));
    }

    #[test]
    fn a_poster_turns_wherever_a_sign_is_drawn() {
        let shader = include_str!("../../shaders/poster.wgsl");
        for (name, [x, y]) in [
            ("CONNECTIONS_SIGN", CONNECTIONS_SIGN),
            ("MENU_SIGN", MENU_SIGN),
            ("SIGN_REACH", SIGN_REACH),
        ] {
            let drawn =
                format!("const {name}: vec2<f32> = vec2<f32>({x}, {y});");
            assert!(shader.contains(&drawn), "{drawn}");
        }

        let (mut program, bounds, _) = fixture(1.0);
        program.face = PosterFace::Front;
        program.menu.connections_hint = true;
        program.on_click = Some(UiMessage::NoOp);
        let (origin, size) =
            poster_position_and_size(&bounds, program.bounds.as_ref());
        let place = |x: f32, y: f32| {
            Point::new(origin[0] + size[0] * x, origin[1] + size[1] * y)
        };
        let turned = |program: &PosterProgram, at: Point| {
            let said = click(program, bounds, at, at);
            match said {
                Some(UiMessage::PosterMenu(turn)) => Some(turn),
                Some(UiMessage::NoOp) => None,
                other => panic!("neither the menu nor the title: {other:?}"),
            }
        };
        let [across, down] = SIGN_REACH;
        for [x, y] in [CONNECTIONS_SIGN, MENU_SIGN] {
            let upper = y < 0.5;
            for (inside, beside) in [
                (place(x - across + 0.01, y), place(x - across - 0.01, y)),
                (place(x, y - down + 0.01), place(x, y - down - 0.01)),
                (place(x, y + down - 0.01), place(x, y + down + 0.01)),
            ] {
                program.is_hovered = true;
                match turned(&program, inside) {
                    Some(PosterMenuMessage::ShowConnections(key)) if upper => {
                        assert_eq!(Some(key), program.menu_target);
                    }
                    Some(PosterMenuMessage::Open(key)) if !upper => {
                        assert_eq!(Some(key), program.menu_target);
                    }
                    other => panic!("{other:?}"),
                }
                assert!(press(&program, bounds, inside).1);
                assert!(turned(&program, beside).is_none());
                assert!(!press(&program, bounds, beside).1);
                // The press has to end where it began.
                assert!(click(&program, bounds, inside, beside).is_none());
                assert!(click(&program, bounds, beside, inside).is_none());
                // Nothing is drawn there before the pointer comes.
                program.is_hovered = false;
                assert!(turned(&program, inside).is_none());
            }
        }
    }

    #[test]
    fn a_sign_can_be_told_from_a_white_cover() {
        use ferrex_player_kit::word;
        let shader = include_str!("../../shaders/poster.wgsl");
        let value = |name: &str| -> f32 {
            let start = format!("const {name}: f32 = ");
            let (_, rest) = shader.split_once(&start).unwrap();
            rest.split_once(';').unwrap().0.parse().unwrap()
        };
        let grey = |light| Color::from_linear_rgba(light, light, light, 1.0);
        for (sign, shade) in [
            (Color::WHITE, value("SHADE")),
            (word::LEAD, value("SHADE_POINTED")),
            // The least light that the shader leaves an accent.
            (grey(0.28), value("SHADE_POINTED")),
        ] {
            // Under the pointer half of the light of a cover is left.
            let beside = grey(0.5 * (1.0 - shade));
            let contrast = sign.relative_contrast(beside);
            assert!(contrast >= 3.0, "{sign:?}: {contrast}");
        }
    }

    #[test]
    fn a_double_click_on_a_sign_does_nothing_but_turn_the_poster() {
        let (mut program, bounds, _) = fixture(1.0);
        program.is_hovered = true;
        program.menu.connections_hint = true;
        let (origin, size) =
            poster_position_and_size(&bounds, program.bounds.as_ref());
        for [x, y] in [CONNECTIONS_SIGN, MENU_SIGN] {
            let at =
                Point::new(origin[0] + size[0] * x, origin[1] + size[1] * y);
            let mut state = PosterState::default();
            program.face = PosterFace::Front;
            let first = click_again(&program, &mut state, bounds, at, at);
            assert!(first.is_some());
            // The menu lies there by the time of the second click.
            program.face = PosterFace::Back;
            let second = click_again(&program, &mut state, bounds, at, at);
            assert!(second.is_none());
            // Later on a click means the row that can be seen.
            state.turned_at = Instant::now().checked_sub(DOUBLE_CLICK);
            let later = click_again(&program, &mut state, bounds, at, at);
            assert!(matches!(
                later,
                Some(UiMessage::PosterMenu(PosterMenuMessage::ButtonClicked(
                    ..
                )))
            ));
        }
    }

    #[test]
    fn a_press_beside_an_open_menu_closes_it() {
        let (mut program, bounds, save) = fixture(1.0);
        let caption = Point::new(save.x, bounds.y + bounds.height - 40.0);
        let elsewhere = Point::new(bounds.x + 2.0 * bounds.width, save.y);
        for beside in [caption, elsewhere] {
            let (said, kept) = press(&program, bounds, beside);
            assert!(
                matches!(
                    &said,
                    Some(UiMessage::PosterMenu(PosterMenuMessage::Close(key)))
                        if Some(key) == program.menu_target.as_ref()
                ),
                "{said:?}"
            );
            // It also does what a press there does without a menu.
            assert!(!kept);
        }
        assert!(press(&program, bounds, save).0.is_none());
        program.face = PosterFace::Front;
        assert!(press(&program, bounds, elsewhere).0.is_none());
    }

    #[test]
    fn poster_connections_uses_the_last_row_in_both_modes() {
        for scale in [1., 1.5] {
            let (mut program, bounds, save) = fixture(scale);
            let (origin, size) =
                poster_position_and_size(&bounds, program.bounds.as_ref());
            let target = Point::new(save.x, origin[1] + size[1] * 0.9);
            assert!(click(&program, bounds, save, target).is_none());
            for controller in [false, true] {
                program.menu.controller = controller;
                assert!(matches!(click(&program, bounds, target, target),
                    Some(UiMessage::PosterMenu(PosterMenuMessage::ButtonClicked(key, MenuButton::Connections)))
                        if Some(&key) == program.menu_target.as_ref()
                ));
            }
        }
    }

    #[test]
    fn dragging_between_menu_rows_does_not_trigger_another_command() {
        for scale in [1., 1.5] {
            let (program, bounds, save) = fixture(scale);
            let (origin, size) =
                poster_position_and_size(&bounds, program.bounds.as_ref());
            let play = Point::new(save.x, origin[1] + size[1] * 0.1);
            assert!(matches!(
                click(&program, bounds, play, play),
                Some(UiMessage::PosterMenu(PosterMenuMessage::ButtonClicked(
                    _,
                    MenuButton::Play
                )))
            ));
            assert!(click(&program, bounds, save, play).is_none());
            assert!(click(&program, bounds, play, save).is_none());
        }
    }

    #[test]
    fn poster_reserved_padding_and_text_do_not_activate_actions() {
        let (mut program, bounds, save) = fixture(1.0);
        let padding = Point::new(bounds.x + 1.0, bounds.y + 1.0);
        let text = Point::new(save.x, bounds.y + bounds.height - 40.0);
        for outside in [padding, text] {
            assert!(click(&program, bounds, outside, save).is_none());
            assert!(click(&program, bounds, save, outside).is_none());
            assert!(
                program
                    .update(
                        &mut PosterState::default(),
                        &Event::Mouse(mouse::Event::ButtonPressed(
                            mouse::Button::Right
                        )),
                        bounds,
                        mouse::Cursor::Available(outside),
                    )
                    .is_none()
            );
        }
        program.face = PosterFace::Front;
        let (position, size) =
            poster_position_and_size(&bounds, program.bounds.as_ref());
        let center = Point::new(
            position[0] + size[0] * 0.5,
            position[1] + size[1] * 0.5,
        );
        assert!(matches!(
            click(&program, bounds, center, center),
            Some(UiMessage::NoOp)
        ));
        assert!(click(&program, bounds, text, text).is_none());
    }

    #[test]
    fn a_poster_plays_wherever_its_play_button_is_drawn() {
        let shader = include_str!("../../shaders/poster.wgsl");
        assert!(shader.contains(&format!(
            "const PLAY_BUTTON_SIDE: f32 = {PLAY_BUTTON_SIDE};"
        )));

        let (mut program, bounds, _) = fixture(1.0);
        program.face = PosterFace::Front;
        let (position, size) =
            poster_position_and_size(&bounds, program.bounds.as_ref());
        // The button is a square, whatever the shape of the poster.
        let half = size[1] * PLAY_BUTTON_SIDE / 2.0;
        for (across, down) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        {
            let at = |reach: f32| {
                Point::new(
                    position[0] + size[0] * 0.5 + across * reach,
                    position[1] + size[1] * 0.5 + down * reach,
                )
            };
            let (inside, outside) = (at(half - 1.0), at(half + 1.0));
            assert!(click(&program, bounds, inside, inside).is_some());
            assert!(click(&program, bounds, outside, outside).is_none());
        }
    }
}
