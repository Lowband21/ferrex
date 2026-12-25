use crate::{
    domains::ui::{
        menu::{MenuAppearance, MenuButton, PosterMenuMessage},
        messages::UiMessage,
    },
    infra::constants::layout::poster::PLAY_BUTTON_SIDE,
    infra::shader_widgets::poster::{
        PosterFace, PosterInstanceKey,
        animation::{AnimatedPosterBounds, PosterAnimationType},
        ensure_batch_registration,
        primitive::PosterPrimitive,
        render_pipeline::poster_position_and_size,
        state::PosterState,
    },
};

use iced::{
    Color, Event, Point, Rectangle,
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
    pub radius: f32,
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
    pub on_edit: Option<UiMessage>,
    pub on_options: Option<UiMessage>,
    pub on_click: Option<UiMessage>,
    pub face: PosterFace,
    pub(crate) menu: MenuAppearance,
    /// Title text to render below the poster
    pub title: Option<String>,
    /// Meta text (e.g., year) to render below the title
    pub meta: Option<String>,
}

/// Whether a position, as [`poster_hit_position`] gives it, lies on the square
/// play button. The button is measured in heights of the poster, so its width
/// depends on the poster's shape.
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
    fn shows_connections(&self) -> bool {
        self.menu.connections_hint
            && !self.menu.controller
            && self.menu_target.is_some()
            && self.on_edit.is_none()
    }

    fn hit(&self, point: Point) -> Option<MenuButton> {
        if self.face == PosterFace::Back {
            MenuButton::from_position(point.y)
                .filter(|b| self.menu.unavailable.allows(*b))
        } else if self.shows_connections()
            && self.is_hovered
            && (0.76..=0.94).contains(&point.x)
            && (0.09..=0.21).contains(&point.y)
        {
            Some(MenuButton::Connections)
        } else {
            None
        }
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
        _bounds: Rectangle,
    ) -> Self::Primitive {
        ensure_batch_registration();

        // Use mouse position from state instead of cursor
        let mouse_position = state.mouse_position;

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
            radius: self.radius,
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
                    let normalized = poster_hit_position(
                        bounds,
                        self.bounds.as_ref(),
                        cursor.position()?,
                    )?;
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
                        let norm_x = normalized.x;
                        let norm_y = normalized.y;

                        // Check if we're on the backface (menu mode)
                        if self.face == PosterFace::Back {
                            // Backface menu button click detection
                            if let Some(ref target) = self.menu_target
                                && MenuButton::in_x_bounds(norm_x)
                                && let Some(button) =
                                    MenuButton::from_position(norm_y)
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

                        if released == Some(MenuButton::Connections)
                            && let Some(key) = &self.menu_target
                        {
                            return Some(iced::widget::Action::publish(
                                UiMessage::PosterMenu(
                                    PosterMenuMessage::ShowConnections(
                                        key.clone(),
                                    ),
                                ),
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
                        // Top-right edit button (radius 0.06 at 0.85, 0.15)
                        else if (0.79..=0.91).contains(&norm_x)
                            && (0.09..=0.21).contains(&norm_y)
                        {
                            if let Some(on_edit) = &self.on_edit {
                                log::debug!("Edit button clicked (release)!");
                                return Some(iced::widget::Action::publish(
                                    on_edit.clone(),
                                ));
                            }
                        }
                        // Bottom-right options button (radius 0.06 at 0.85, 0.85)
                        else if (0.79..=0.91).contains(&norm_x)
                            && (0.79..=0.91).contains(&norm_y)
                        {
                            if let Some(on_options) = &self.on_options {
                                log::debug!(
                                    "Options button clicked (release)!"
                                );
                                return Some(iced::widget::Action::publish(
                                    on_options.clone(),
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
            radius: 8.0,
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
            on_edit: None,
            on_options: None,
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
        program.update(
            &mut state,
            &Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            bounds,
            mouse::Cursor::Available(press),
        );
        program
            .update(
                &mut state,
                &Event::Mouse(mouse::Event::ButtonReleased(
                    mouse::Button::Left,
                )),
                bounds,
                mouse::Cursor::Available(release),
            )
            .and_then(|action| action.into_inner().0)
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
        program.on_edit = Some(UiMessage::NoOp);
        assert!(matches!(
            click(&program, bounds, corner, corner),
            Some(UiMessage::NoOp)
        ));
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
