use iced::Subscription;
use iced::event;
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers};
use iced::widget::Id;
use once_cell::sync::Lazy;

/// Focus groups that should opt into managed traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FocusArea {
    AuthFirstRunSetup,
    AuthFirstRunCode,
    AuthFirstRunPinSetup,
    AuthPreAuthLogin,
    AuthPasswordEntry,
    AuthPinEntry,
    AuthPinSetup,
    AuthServerRecovery,
    AuthServerEditor,
}

/// Messages emitted by focus infra.
#[derive(Debug, Clone)]
pub enum FocusMessage {
    Activate(FocusArea),
    Request {
        window: crate::domains::ui::windows::WindowKind,
        action: super::input_focus::Action,
    },
    Apply {
        scope: Id,
        action: super::input_focus::Action,
    },
    Clear,
    Traverse {
        backwards: bool,
    },
    TraverseProbeResult {
        input_generation: u64,
        generation: u64,
        backwards: bool,
        focused: Vec<(Id, bool)>,
    },
}

impl FocusMessage {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Request { .. } => "Focus::Request",
            Self::Apply { .. } => "Focus::Apply",
            Self::Activate(_) => "Focus::Activate",
            Self::Clear => "Focus::Clear",
            Self::Traverse { backwards: true } => "Focus::TraverseBackward",
            Self::Traverse { backwards: false } => "Focus::TraverseForward",
            Self::TraverseProbeResult {
                backwards: true, ..
            } => "Focus::TraverseBackwardResolved",
            Self::TraverseProbeResult {
                backwards: false, ..
            } => "Focus::TraverseForwardResolved",
        }
    }
}

type FocusId = &'static Lazy<Id>;

/// Tracks the currently active focus context.
#[derive(Debug, Default)]
pub struct FocusManager {
    active: Option<ActiveArea>,
    input_scene: Option<String>,
    input_generation: u64,
    generation: u64,
}

#[derive(Debug)]
struct ActiveArea {
    area: FocusArea,
    has_multiple_fields: bool,
}

impl FocusManager {
    pub fn input_generation(&self) -> u64 {
        self.input_generation
    }
    pub fn synchronize_input_scene(&mut self, scene: String) {
        if self.input_scene.as_ref() != Some(&scene) {
            self.input_scene = Some(scene);
            self.input_generation = self.input_generation.wrapping_add(1);
        }
    }

    /// Activate a focus group and request the first field to receive focus.
    pub fn activate(&mut self, area: FocusArea) -> Option<Id> {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.area == area)
        {
            return None;
        }
        let fields = area.fields();
        if fields.is_empty() {
            self.active = None;
            return None;
        }

        self.generation = self.generation.wrapping_add(1);
        self.active = Some(ActiveArea {
            area,
            has_multiple_fields: fields.len() > 1,
        });

        fields.first().map(|lazy| (**lazy).clone())
    }

    /// A factory replacement reuses windows but never the preceding input scope.
    /// Preserve the serial generation floor without carrying its focus group.
    pub fn rebind_input_lifetime(&mut self, previous: u64) {
        self.active = None;
        self.input_scene = None;
        self.input_generation = previous.wrapping_add(1);
    }

    /// Clear any active focus group.
    pub fn clear(&mut self) {
        self.active = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// Determine if the current context supports tab traversal.
    pub fn allow_traversal(&self) -> bool {
        // Rationale: Enable Tab traversal whenever a focus area is active,
        // even if it has a single text field (e.g., password-only screens).
        self.active.is_some()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_generation(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn active_field_ids(&self) -> Option<Vec<Id>> {
        let fields = self.active.as_ref()?.area.fields();
        Some(fields.iter().map(|lazy| (**lazy).clone()).collect())
    }

    pub fn resolve_traverse(
        &self,
        backwards: bool,
        focused: Option<&Id>,
    ) -> Option<Id> {
        let present = self.active_field_ids()?;

        self.resolve_traverse_present(backwards, focused, &present)
    }

    pub fn resolve_traverse_present(
        &self,
        backwards: bool,
        focused: Option<&Id>,
        present: &[Id],
    ) -> Option<Id> {
        let active = self.active.as_ref()?;

        let ordered_present: Vec<Id> = self
            .active_field_ids()?
            .into_iter()
            .filter(|id| present.iter().any(|p| p == id))
            .collect();

        let first = ordered_present.first().cloned()?;

        // Important UX: `iced::widget::operation::focus_next()` will unfocus the
        // only field if there's exactly one focusable widget. We explicitly keep
        // focus on the single field for password-only screens.
        if !active.has_multiple_fields || ordered_present.len() <= 1 {
            return Some(first);
        }

        let Some(current_index) =
            focused.and_then(|id| ordered_present.iter().position(|x| x == id))
        else {
            return Some(if backwards {
                ordered_present.last().cloned().unwrap_or(first)
            } else {
                first
            });
        };

        let next_index = if backwards {
            if current_index == 0 {
                ordered_present.len() - 1
            } else {
                current_index - 1
            }
        } else if current_index + 1 >= ordered_present.len() {
            0
        } else {
            current_index + 1
        };

        ordered_present.get(next_index).cloned()
    }
}

impl FocusArea {
    fn fields(self) -> &'static [FocusId] {
        match self {
            FocusArea::AuthFirstRunSetup => AUTH_FIRST_RUN_FIELDS,
            FocusArea::AuthFirstRunCode => AUTH_FIRST_RUN_CODE_FIELDS,
            FocusArea::AuthFirstRunPinSetup => AUTH_FIRST_RUN_PIN_FIELDS,
            FocusArea::AuthPreAuthLogin => AUTH_PRE_AUTH_FIELDS,
            FocusArea::AuthPasswordEntry => AUTH_PASSWORD_ENTRY_FIELDS,
            FocusArea::AuthPinEntry => AUTH_PIN_ENTRY_FIELDS,
            FocusArea::AuthPinSetup => AUTH_PIN_SETUP_FIELDS,
            FocusArea::AuthServerRecovery => AUTH_SERVER_RECOVERY_FIELDS,
            FocusArea::AuthServerEditor => AUTH_SERVER_EDITOR_FIELDS,
        }
    }
}

/// Keyboard subscription that promotes Tab / Shift+Tab into focus messages.
pub fn subscription() -> Subscription<FocusMessage> {
    event::listen_with(on_event)
}

pub(crate) fn on_event(
    event: iced::Event,
    status: event::Status,
    _window: iced::window::Id,
) -> Option<FocusMessage> {
    if status == event::Status::Captured {
        return None;
    }
    let iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        ..
    }) = event
    else {
        return None;
    };
    on_key_press(key, modifiers)
}

pub(crate) fn on_key_press(
    key: Key,
    modifiers: Modifiers,
) -> Option<FocusMessage> {
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }

    match key.as_ref() {
        Key::Named(Named::Tab) => Some(FocusMessage::Traverse {
            backwards: modifiers.shift(),
        }),
        _ => None,
    }
}

/// Stable identity for a spatial focus target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SpatialFocusId(String);

impl SpatialFocusId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SpatialFocusId {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for SpatialFocusId {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

/// Screen-space rectangle used by spatial navigation scoring.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl FocusRect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn center_x(self) -> f32 {
        self.x + self.width / 2.0
    }

    pub fn center_y(self) -> f32 {
        self.y + self.height / 2.0
    }
}

/// Margins used to grow a rendered layout box into a focus rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusMargins {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

impl FocusMargins {
    pub const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    pub fn all(value: f32) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub fn symmetric(horizontal: f32, vertical: f32) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }
}

/// Layout-derived box for constructing a spatial focus rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusLayoutRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl FocusLayoutRect {
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            ..self
        }
    }

    pub fn expanded(self, margins: FocusMargins) -> Self {
        Self {
            x: self.x - margins.left,
            y: self.y - margins.top,
            width: (self.width + margins.left + margins.right).max(0.0),
            height: (self.height + margins.top + margins.bottom).max(0.0),
        }
    }

    pub fn into_focus_rect(self) -> FocusRect {
        FocusRect::new(self.x, self.y, self.width, self.height)
    }
}

impl From<FocusLayoutRect> for FocusRect {
    fn from(value: FocusLayoutRect) -> Self {
        value.into_focus_rect()
    }
}

/// Small deterministic builder for layout-derived spatial focus targets.
#[derive(Debug, Clone)]
pub struct SpatialFocusBuilder<Id = SpatialFocusId> {
    focusables: Vec<SpatialFocusable<Id>>,
}

impl<Id> Default for SpatialFocusBuilder<Id> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Id> SpatialFocusBuilder<Id> {
    pub fn new() -> Self {
        Self {
            focusables: Vec::new(),
        }
    }

    pub fn push_rect(
        &mut self,
        id: impl Into<Id>,
        rect: FocusRect,
    ) -> &mut Self {
        self.focusables.push(SpatialFocusable::new(id, rect));
        self
    }

    pub fn push_layout(
        &mut self,
        id: impl Into<Id>,
        layout: FocusLayoutRect,
    ) -> &mut Self {
        self.push_rect(id, layout.into_focus_rect())
    }

    pub fn push_layout_if(
        &mut self,
        id: impl Into<Id>,
        layout: FocusLayoutRect,
        visible: bool,
        enabled: bool,
    ) -> &mut Self {
        if visible && enabled {
            self.push_layout(id, layout);
        }
        self
    }

    pub fn build(self) -> Vec<SpatialFocusable<Id>> {
        self.focusables
    }
}

/// Direction for spatial focus movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpatialDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Semantic actions produced by remote, gamepad, or keyboard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpatialAction {
    Move(SpatialDirection),
    Activate,
    Back,
    Search,
    Menu,
}

/// Focus target in a spatial focus graph.
#[derive(Debug, Clone, PartialEq)]
pub struct SpatialFocusable<Id = SpatialFocusId> {
    pub id: Id,
    pub rect: FocusRect,
    pub enabled: bool,
}

impl<Id> SpatialFocusable<Id> {
    pub fn new(id: impl Into<Id>, rect: FocusRect) -> Self {
        Self {
            id: id.into(),
            rect,
            enabled: true,
        }
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// UI-agnostic spatial focus engine for directional navigation.
#[derive(Debug, Clone)]
pub struct SpatialFocusState<Id = SpatialFocusId> {
    focused: Option<Id>,
    focusables: Vec<SpatialFocusable<Id>>,
}

impl<Id> Default for SpatialFocusState<Id> {
    fn default() -> Self {
        Self {
            focused: None,
            focusables: Vec::new(),
        }
    }
}

impl<Id> SpatialFocusState<Id>
where
    Id: Clone + Eq,
{
    pub fn set_focusables(&mut self, focusables: Vec<SpatialFocusable<Id>>) {
        self.focusables = focusables;

        let focused_still_valid =
            self.focused.as_ref().is_some_and(|focused| {
                self.focusables.iter().any(|candidate| {
                    candidate.enabled && candidate.id.eq(focused)
                })
            });

        if !focused_still_valid {
            self.focused = self
                .focusables
                .iter()
                .find(|candidate| candidate.enabled)
                .map(|candidate| candidate.id.clone());
        }
    }

    pub fn focused(&self) -> Option<&Id> {
        self.focused.as_ref()
    }

    pub fn focus(&mut self, id: impl Into<Id>) -> bool {
        let id = id.into();
        if self
            .focusables
            .iter()
            .any(|candidate| candidate.enabled && candidate.id.eq(&id))
        {
            self.focused = Some(id);
            true
        } else {
            false
        }
    }

    pub fn move_focus(&mut self, direction: SpatialDirection) -> Option<&Id> {
        if self.focused.is_none() {
            self.focused = self
                .focusables
                .iter()
                .find(|candidate| candidate.enabled)
                .map(|candidate| candidate.id.clone());
            return self.focused.as_ref();
        }

        let current_id = self.focused.as_ref()?;
        let current = self.focusables.iter().find(|candidate| {
            candidate.enabled && candidate.id.eq(current_id)
        })?;

        let next = self
            .focusables
            .iter()
            .filter(|candidate| {
                candidate.enabled && !candidate.id.eq(&current.id)
            })
            .filter_map(|candidate| {
                directional_score(current.rect, candidate.rect, direction)
                    .map(|score| (candidate.id.clone(), score))
            })
            .min_by(|(_, a), (_, b)| a.total_cmp(b));

        if let Some((id, _)) = next {
            self.focused = Some(id);
        }

        self.focused.as_ref()
    }

    /// Moves like [`Self::move_focus`], but stops at what lies in the way
    /// there, and goes left or right to what stands beside it, if there is
    /// anything. Pages whose cards stand in even columns do not use it, so that
    /// Down leads from "Play" straight to "Play" on the card below.
    pub fn move_focus_stopping(
        &mut self,
        direction: SpatialDirection,
    ) -> Option<&Id> {
        let before = self.focused.clone();
        self.move_focus(direction);
        let stop = before.and_then(|from| match direction {
            SpatialDirection::Up | SpatialDirection::Down => {
                self.first_passed(&from, direction)
            }
            SpatialDirection::Left | SpatialDirection::Right => {
                self.beside(&from, direction)
            }
        });
        if stop.is_some() {
            self.focused = stop;
        }
        self.focused.as_ref()
    }

    /// Where something is that can take the focus.
    fn place(&self, id: &Id) -> Option<FocusRect> {
        let mut all = self.focusables.iter();
        all.find(|one| one.enabled && one.id == *id)
            .map(|one| one.rect)
    }

    /// The next one in the row of `from`. The middle of a wide entry is far
    /// from its end, so something in another row can be nearer to it.
    fn beside(&self, from: &Id, direction: SpatialDirection) -> Option<Id> {
        let from = self.place(from)?;
        self.focusables
            .iter()
            .filter(|one| one.enabled && in_a_row(from, one.rect))
            .filter_map(|one| {
                directional_score(from, one.rect, direction)
                    .map(|score| (one, score))
            })
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(one, _)| one.id.clone())
    }

    /// The first of what the focus went past, coming from `from`.
    fn first_passed(
        &self,
        from: &Id,
        direction: SpatialDirection,
    ) -> Option<Id> {
        let from = self.place(from)?;
        let to = self.place(self.focused.as_ref()?)?;
        let passed = self
            .focusables
            .iter()
            .filter(|one| one.enabled)
            .filter(|one| in_the_way(from, to, one.rect, direction))
            .collect::<Vec<_>>();
        let away = |rect: FocusRect| (rect.center_y() - from.center_y()).abs();
        let row = passed
            .iter()
            .map(|one| one.rect)
            .min_by(|a, b| away(*a).total_cmp(&away(*b)))?;
        // Buttons of one row can differ a little in height, so the row comes
        // first and then the best one in it.
        passed
            .into_iter()
            .filter(|one| in_a_row(row, one.rect))
            .filter_map(|one| {
                directional_score(from, one.rect, direction)
                    .map(|score| (one, score))
            })
            .min_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(one, _)| one.id.clone())
    }
}

/// What touches may overlap by a fraction, once it is laid out.
const SLACK: f32 = 1.0;

/// Whether two of them stand side by side, at least in part.
fn in_a_row(one: FocusRect, other: FocusRect) -> bool {
    one.y + SLACK < other.y + other.height
        && other.y + SLACK < one.y + one.height
}

/// Whether `other` lies between the two, right below or above `from` or on the
/// line between their middles. What is wide has its middle far off to the
/// side, so by their middles alone the focus would pass a whole list to reach
/// the button behind it, or the buttons below a field to reach something
/// further down.
fn in_the_way(
    from: FocusRect,
    to: FocusRect,
    other: FocusRect,
    direction: SpatialDirection,
) -> bool {
    let (upper, lower) = match direction {
        SpatialDirection::Down => (from, to),
        SpatialDirection::Up => (to, from),
        SpatialDirection::Left | SpatialDirection::Right => return false,
    };
    if other.y + SLACK < upper.y + upper.height
        || other.y + other.height > lower.y + SLACK
    {
        return false;
    }
    let right = other.x + other.width;
    let facing =
        other.x + SLACK < from.x + from.width && from.x + SLACK < right;
    let part = (other.center_y() - from.center_y())
        / (to.center_y() - from.center_y());
    let x = from.center_x() + part * (to.center_x() - from.center_x());
    facing || (other.x..=right).contains(&x)
}

fn directional_score(
    current: FocusRect,
    candidate: FocusRect,
    direction: SpatialDirection,
) -> Option<f32> {
    let dx = candidate.center_x() - current.center_x();
    let dy = candidate.center_y() - current.center_y();

    let (primary, secondary) = match direction {
        SpatialDirection::Up if dy < 0.0 => (-dy, dx.abs()),
        SpatialDirection::Down if dy > 0.0 => (dy, dx.abs()),
        SpatialDirection::Left if dx < 0.0 => (-dx, dy.abs()),
        SpatialDirection::Right if dx > 0.0 => (dx, dy.abs()),
        _ => return None,
    };

    // Cross-axis distance is weighted to avoid surprising diagonal jumps.
    Some(primary + secondary * 4.0 + (dx * dx + dy * dy).sqrt() * 0.01)
}

/// A focus occurrence: the same entity can appear in several rows and actions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SemanticFocusKey {
    pub region: String,
    pub entity: String,
    pub action: String,
}

impl SemanticFocusKey {
    pub fn new(
        region: impl Into<String>,
        entity: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        Self {
            region: region.into(),
            entity: entity.into(),
            action: action.into(),
        }
    }
}

/// Shared focus registration for ten-foot leaves. Register logical targets,
/// including offscreen items, in content coordinates; the leaf owns scrolling.
/// Only presentation is retained here, never commands or domain snapshots.
#[derive(Debug, Clone, Default)]
pub struct SemanticFocusState {
    scene: String,
    spatial: SpatialFocusState<SemanticFocusKey>,
    remembered: std::collections::HashMap<String, SemanticFocusReturn>,
    modals: Vec<(String, SpatialFocusState<SemanticFocusKey>)>,
}

#[derive(Debug, Clone)]
struct SemanticFocusReturn {
    key: SemanticFocusKey,
    ordinal: usize,
}

impl SemanticFocusState {
    pub fn register(
        &mut self,
        scene: impl Into<String>,
        targets: Vec<SpatialFocusable<SemanticFocusKey>>,
    ) {
        let scene = scene.into();
        // A background refresh cannot replace the active modal's focus graph.
        if !self.modals.is_empty() && scene != self.scene {
            return;
        }
        let old = if scene == self.scene {
            self.current_return()
        } else {
            self.remembered.get(&scene).cloned()
        };
        self.remember();
        self.scene = scene;
        self.spatial.set_focusables(targets);
        if let Some(SemanticFocusReturn { key, ordinal }) = old {
            if !self.spatial.focus(key.clone()) {
                let siblings = self
                    .spatial
                    .focusables
                    .iter()
                    .filter(|node| node.enabled && node.id.region == key.region)
                    .collect::<Vec<_>>();
                if !siblings.is_empty() {
                    let index = ordinal.min(siblings.len() - 1);
                    self.spatial.focused = Some(siblings[index].id.clone());
                }
            }
        }
        self.remember();
    }

    pub fn focused(&self) -> Option<&SemanticFocusKey> {
        self.spatial.focused()
    }

    pub fn focus(&mut self, key: SemanticFocusKey) -> bool {
        let focused = self.spatial.focus(key);
        self.remember();
        focused
    }

    pub fn move_focus(
        &mut self,
        direction: SpatialDirection,
    ) -> Option<&SemanticFocusKey> {
        // Horizontal motion stays in its logical row, even beyond the viewport.
        if matches!(direction, SpatialDirection::Left | SpatialDirection::Right)
            && let Some(current) = self.spatial.focusables.iter().find(|node| {
                node.enabled && Some(&node.id) == self.spatial.focused()
            })
        {
            let next = self
                .spatial
                .focusables
                .iter()
                .filter(|node| {
                    node.enabled
                        && node.id != current.id
                        && node.id.region == current.id.region
                })
                .filter_map(|node| {
                    directional_score(current.rect, node.rect, direction)
                        .map(|score| (node.id.clone(), score))
                })
                .min_by(|(_, a), (_, b)| a.total_cmp(b));
            if let Some((key, _)) = next {
                self.spatial.focused = Some(key);
            }
        } else {
            self.spatial.move_focus(direction);
        }
        self.remember();
        self.focused()
    }

    pub fn push_modal(
        &mut self,
        scene: impl Into<String>,
        targets: Vec<SpatialFocusable<SemanticFocusKey>>,
    ) {
        let scene = scene.into();
        if scene == self.scene {
            self.register(scene, targets);
            return;
        }
        self.modals.push((self.scene.clone(), self.spatial.clone()));
        self.scene = scene.clone();
        self.spatial = SpatialFocusState::default();
        self.register(scene, targets);
    }

    /// Re-register the current logical parent data after closing the modal so
    /// deleted or denied openers reconcile to a valid sibling.
    pub fn pop_modal(&mut self) -> bool {
        let Some((scene, spatial)) = self.modals.pop() else {
            return false;
        };
        self.scene = scene;
        self.spatial = spatial;
        self.remember();
        true
    }

    pub fn modal_open(&self) -> bool {
        !self.modals.is_empty()
    }

    fn remember(&mut self) {
        if let Some(saved) = self.current_return() {
            self.remembered.insert(self.scene.clone(), saved);
        }
    }

    fn current_return(&self) -> Option<SemanticFocusReturn> {
        let key = self.spatial.focused.clone()?;
        let ordinal = self
            .spatial
            .focusables
            .iter()
            .filter(|node| node.enabled && node.id.region == key.region)
            .position(|node| node.id == key)?;
        Some(SemanticFocusReturn { key, ordinal })
    }
}

#[cfg(test)]
mod semantic_focus_tests {
    use super::*;

    fn node(
        region: &str,
        entity: &str,
        x: f32,
        y: f32,
    ) -> SpatialFocusable<SemanticFocusKey> {
        SpatialFocusable::new(
            SemanticFocusKey::new(region, entity, "open"),
            FocusRect::new(x, y, 100.0, 100.0),
        )
    }

    #[test]
    fn logical_row_reaches_offscreen_data_without_crossing_to_another_region() {
        let mut focus = SemanticFocusState::default();
        focus.register(
            "home",
            vec![
                node("continue", "a", 0.0, 0.0),
                node("continue", "b", 150.0, 0.0),
                node("other", "nearby", 260.0, 1.0),
                node("continue", "offscreen", 4000.0, 0.0),
            ],
        );
        focus.move_focus(SpatialDirection::Right);
        focus.move_focus(SpatialDirection::Right);
        assert_eq!(focus.focused().unwrap().entity, "offscreen");
        focus.move_focus(SpatialDirection::Right);
        assert_eq!(focus.focused().unwrap().entity, "offscreen");
    }

    #[test]
    fn refresh_preserves_identity_and_removed_opener_uses_its_neighbor() {
        let mut focus = SemanticFocusState::default();
        focus.register(
            "library:movies",
            vec![
                node("titles", "a", 0.0, 0.0),
                node("titles", "b", 150.0, 0.0),
                node("titles", "c", 300.0, 0.0),
            ],
        );
        focus.focus(SemanticFocusKey::new("titles", "b", "open"));
        focus.register(
            "library:movies",
            vec![
                node("titles", "b", 0.0, 0.0),
                node("titles", "a", 150.0, 0.0),
                node("titles", "c", 300.0, 0.0),
            ],
        );
        assert_eq!(focus.focused().unwrap().entity, "b");
        focus.register(
            "library:movies",
            vec![
                node("toolbar", "sort", 0.0, -200.0),
                node("titles", "a", 0.0, 0.0),
                node("titles", "c", 150.0, 0.0),
            ],
        );
        assert_eq!(focus.focused().unwrap().entity, "a");
    }

    #[test]
    fn modal_rejects_background_refresh_and_restores_the_semantic_opener() {
        let mut focus = SemanticFocusState::default();
        focus.register(
            "history",
            vec![
                node("sessions", "old", 0.0, 0.0),
                node("sessions", "selected", 0.0, 150.0),
            ],
        );
        focus.focus(SemanticFocusKey::new("sessions", "selected", "open"));
        focus.push_modal(
            "clear-history",
            vec![
                node("confirmation", "cancel", 0.0, 0.0),
                node("confirmation", "clear", 150.0, 0.0),
            ],
        );
        focus.register(
            "history",
            vec![node("sessions", "unexpected", 0.0, 0.0)],
        );
        focus.move_focus(SpatialDirection::Right);
        assert_eq!(focus.focused().unwrap().entity, "clear");
        assert!(focus.pop_modal());
        assert_eq!(focus.focused().unwrap().entity, "selected");
        assert!(!focus.modal_open());
    }

    #[test]
    fn completion_scene_return_uses_its_own_ordinal_and_admitted_region_neighbor()
     {
        let mut focus = SemanticFocusState::default();
        focus.register(
            "collection:a",
            vec![
                node("toolbar", "edit-a", 0.0, -100.0),
                node("members", "a0", 0.0, 0.0),
                node("members", "a1", 100.0, 0.0),
                node("members", "a2", 200.0, 0.0),
                node("members", "a3", 300.0, 0.0),
            ],
        );
        focus.focus(SemanticFocusKey::new("members", "a2", "open"));
        focus.register("collection:b", vec![node("members", "b0", 0.0, 0.0)]);
        focus.register(
            "collection:a",
            vec![
                node("toolbar", "edit-a", 0.0, -100.0),
                node("members", "a0", 0.0, 0.0),
                node("members", "denied", 50.0, 0.0).disabled(),
                node("members", "a1", 100.0, 0.0),
                node("members", "a3", 200.0, 0.0),
            ],
        );
        assert_eq!(focus.focused().unwrap().entity, "a3");
        focus.register("collection:b", vec![node("members", "b0", 0.0, 0.0)]);
        focus.register("collection:a", vec![node("members", "a0", 0.0, 0.0)]);
        assert_eq!(focus.focused().unwrap().entity, "a0");
    }
}

#[cfg(test)]
mod layout_focus_tests {
    use super::*;

    #[test]
    fn layout_rect_expands_and_translates_into_focus_rect() {
        let rect = FocusLayoutRect::new(10.0, 20.0, 100.0, 50.0)
            .translated(5.0, -10.0)
            .expanded(FocusMargins::symmetric(4.0, 2.0))
            .into_focus_rect();

        assert_eq!(rect, FocusRect::new(11.0, 8.0, 108.0, 54.0));
    }

    #[test]
    fn builder_filters_hidden_and_disabled_targets_in_order() {
        let mut builder = SpatialFocusBuilder::new();

        builder
            .push_layout_if(
                "first",
                FocusLayoutRect::new(0.0, 0.0, 10.0, 10.0),
                true,
                true,
            )
            .push_layout_if(
                "hidden",
                FocusLayoutRect::new(20.0, 0.0, 10.0, 10.0),
                false,
                true,
            )
            .push_layout_if(
                "disabled",
                FocusLayoutRect::new(40.0, 0.0, 10.0, 10.0),
                true,
                false,
            )
            .push_layout_if(
                "second",
                FocusLayoutRect::new(60.0, 0.0, 10.0, 10.0),
                true,
                true,
            );

        let focusables: Vec<SpatialFocusable> = builder.build();
        let ids: Vec<&str> = focusables
            .iter()
            .map(|focusable| focusable.id.as_str())
            .collect();

        assert_eq!(ids, vec!["first", "second"]);
        assert_eq!(focusables[1].rect, FocusRect::new(60.0, 0.0, 10.0, 10.0));
    }
}

#[cfg(test)]
mod spatial_tests {
    use super::*;

    fn rect(x: f32, y: f32) -> FocusRect {
        FocusRect::new(x, y, 100.0, 100.0)
    }

    fn target(id: &'static str, x: f32, y: f32) -> SpatialFocusable {
        SpatialFocusable::new(id, rect(x, y))
    }

    fn focused_id(state: &SpatialFocusState) -> Option<&str> {
        state.focused().map(SpatialFocusId::as_str)
    }

    #[test]
    fn spatial_first_focus_defaults_to_first_enabled_target() {
        let mut state = SpatialFocusState::default();

        state.set_focusables(vec![
            target("disabled", 0.0, 0.0).disabled(),
            target("first", 120.0, 0.0),
            target("second", 240.0, 0.0),
        ]);

        assert_eq!(focused_id(&state), Some("first"));
    }

    #[test]
    fn spatial_right_left_choose_nearest_target_on_axis() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            target("left", 0.0, 0.0),
            target("center", 150.0, 0.0),
            target("right", 300.0, 0.0),
            target("far_right", 600.0, 0.0),
        ]);

        assert!(state.focus("center"));
        assert_eq!(
            state
                .move_focus(SpatialDirection::Right)
                .map(SpatialFocusId::as_str),
            Some("right")
        );

        assert!(state.focus("center"));
        assert_eq!(
            state
                .move_focus(SpatialDirection::Left)
                .map(SpatialFocusId::as_str),
            Some("left")
        );
    }

    #[test]
    fn spatial_up_down_penalize_off_axis_candidates() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            target("center", 100.0, 100.0),
            target("up_aligned", 100.0, -120.0),
            target("up_diagonal", 420.0, 10.0),
            target("down_aligned", 100.0, 320.0),
            target("down_diagonal", 420.0, 190.0),
        ]);

        assert!(state.focus("center"));
        assert_eq!(
            state
                .move_focus(SpatialDirection::Down)
                .map(SpatialFocusId::as_str),
            Some("down_aligned")
        );

        assert!(state.focus("center"));
        assert_eq!(
            state
                .move_focus(SpatialDirection::Up)
                .map(SpatialFocusId::as_str),
            Some("up_aligned")
        );
    }

    fn wide(id: &'static str, x: f32, y: f32, width: f32) -> SpatialFocusable {
        SpatialFocusable::new(id, FocusRect::new(x, y, width, 50.0))
    }

    #[track_caller]
    fn walk(
        state: &mut SpatialFocusState,
        direction: SpatialDirection,
        expected: &[&str],
    ) {
        for id in expected {
            let reached = state.move_focus_stopping(direction);
            assert_eq!(reached.map(SpatialFocusId::as_str), Some(*id));
        }
    }

    #[test]
    fn spatial_up_down_enter_a_list_before_what_is_behind_it() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            wide("back", 0.0, 0.0, 120.0),
            wide("one", 0.0, 100.0, 1600.0),
            wide("two", 0.0, 160.0, 1600.0),
            wide("three", 0.0, 220.0, 1600.0),
            wide("more", 0.0, 280.0, 120.0),
        ]);

        assert!(state.focus("back"));
        let down = ["one", "two", "three", "more"];
        walk(&mut state, SpatialDirection::Down, &down);
        walk(&mut state, SpatialDirection::Up, &["three", "two", "one"]);
    }

    #[test]
    fn spatial_up_down_do_not_jump_over_a_long_entry() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            wide("short", 0.0, 0.0, 180.0),
            wide("long", 0.0, 60.0, 1100.0),
            wide("last", 0.0, 120.0, 120.0),
        ]);

        assert!(state.focus("short"));
        walk(&mut state, SpatialDirection::Down, &["long", "last"]);
        walk(&mut state, SpatialDirection::Up, &["long", "short"]);
    }

    #[test]
    fn spatial_down_from_a_wide_field_stops_at_the_buttons_below_it() {
        let button = |id, x, width, height| {
            SpatialFocusable::new(id, FocusRect::new(x, 80.0, width, height))
        };
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            wide("field", 160.0, 0.0, 1740.0),
            button("search", 24.0, 116.0, 50.0),
            button("edit", 152.0, 190.0, 52.0),
            button("history", 354.0, 226.0, 54.0),
            wide("entry", 40.0, 240.0, 850.0),
            wide("delete", 905.0, 240.0, 135.0),
        ]);

        assert!(state.focus("field"));
        walk(&mut state, SpatialDirection::Down, &["history", "entry"]);
        walk(&mut state, SpatialDirection::Up, &["history"]);
    }

    #[test]
    fn spatial_up_down_pass_what_is_only_beside_the_way() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            wide("above", 900.0, 0.0, 120.0),
            wide("aside", 0.0, 100.0, 600.0),
            wide("off", 600.0, 100.0, 600.0).disabled(),
            wide("below", 900.0, 200.0, 120.0),
        ]);

        assert!(state.focus("above"));
        walk(&mut state, SpatialDirection::Down, &["below"]);
        walk(&mut state, SpatialDirection::Up, &["above"]);
    }

    #[test]
    fn spatial_left_right_stay_in_the_row_of_a_long_entry() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            wide("entry", 0.0, 0.0, 600.0),
            wide("delete", 616.0, 0.0, 120.0),
            wide("previous", 0.0, 70.0, 165.0),
            // Its middle is right below that of the entry, and a little beside.
            wide("next", 255.0, 70.0, 100.0),
            wide("alone", 300.0, 140.0, 80.0),
        ]);

        assert!(state.focus("entry"));
        walk(&mut state, SpatialDirection::Right, &["delete"]);
        walk(&mut state, SpatialDirection::Left, &["entry"]);
        assert!(state.focus("next"));
        walk(&mut state, SpatialDirection::Left, &["previous"]);
        // Where nothing stands beside it, the nearest one still counts.
        assert!(state.focus("alone"));
        walk(&mut state, SpatialDirection::Left, &["next"]);
    }

    #[test]
    fn spatial_disabled_targets_are_skipped() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            target("center", 0.0, 0.0),
            target("disabled_right", 120.0, 0.0).disabled(),
            target("enabled_right", 260.0, 0.0),
        ]);

        assert!(state.focus("center"));
        assert_eq!(
            state
                .move_focus(SpatialDirection::Right)
                .map(SpatialFocusId::as_str),
            Some("enabled_right")
        );
    }

    #[test]
    fn spatial_focus_remains_when_no_candidate_in_direction() {
        let mut state = SpatialFocusState::default();
        state.set_focusables(vec![
            target("center", 0.0, 0.0),
            target("right", 160.0, 0.0),
        ]);

        assert!(state.focus("center"));
        assert_eq!(
            state
                .move_focus(SpatialDirection::Up)
                .map(SpatialFocusId::as_str),
            Some("center")
        );
        assert_eq!(focused_id(&state), Some("center"));
    }

    #[test]
    fn pin_login_focus_group_keeps_single_pin_field_focused() {
        let mut manager = FocusManager::default();

        let first = manager
            .activate(FocusArea::AuthPinEntry)
            .expect("pin login focus target");

        assert_eq!(first, ids::auth_pin_entry());
        assert_eq!(
            manager.resolve_traverse(false, Some(&first)),
            Some(ids::auth_pin_entry())
        );
        assert_eq!(
            manager.resolve_traverse(true, Some(&first)),
            Some(ids::auth_pin_entry())
        );
    }

    #[test]
    fn pin_setup_focus_groups_cycle_between_pin_and_confirmation() {
        let mut manager = FocusManager::default();

        let first = manager
            .activate(FocusArea::AuthPinSetup)
            .expect("pin setup focus target");

        assert_eq!(first, ids::auth_pin_setup_pin());
        assert_eq!(
            manager.resolve_traverse(false, Some(&first)),
            Some(ids::auth_pin_setup_confirm_pin())
        );
        assert_eq!(
            manager.resolve_traverse(true, Some(&first)),
            Some(ids::auth_pin_setup_confirm_pin())
        );
    }

    #[test]
    fn first_run_pin_focus_group_starts_on_pin_field() {
        let mut manager = FocusManager::default();

        let first = manager
            .activate(FocusArea::AuthFirstRunPinSetup)
            .expect("first-run pin focus target");

        assert_eq!(first, ids::auth_first_run_pin());
        assert_eq!(
            manager.resolve_traverse(false, Some(&first)),
            Some(ids::auth_first_run_confirm_pin())
        );
    }
}

/// Convenience helpers for referencing widget identifiers.
pub mod ids {
    use super::*;

    macro_rules! define_focus_id {
        ($fn_name:ident, $static_name:ident, $value:expr) => {
            pub static $static_name: Lazy<Id> = Lazy::new(|| Id::new($value));
            pub fn $fn_name() -> Id {
                (*$static_name).clone()
            }
        };
    }

    define_focus_id!(
        auth_first_run_username,
        AUTH_FIRST_RUN_USERNAME,
        "auth.setup.username"
    );
    define_focus_id!(
        auth_first_run_display_name,
        AUTH_FIRST_RUN_DISPLAY_NAME,
        "auth.setup.display_name"
    );
    define_focus_id!(
        auth_first_run_password,
        AUTH_FIRST_RUN_PASSWORD,
        "auth.setup.password"
    );
    define_focus_id!(
        auth_first_run_confirm_password,
        AUTH_FIRST_RUN_CONFIRM_PASSWORD,
        "auth.setup.confirm_password"
    );
    define_focus_id!(
        auth_first_run_setup_token,
        AUTH_FIRST_RUN_SETUP_TOKEN,
        "auth.setup.setup_token"
    );

    define_focus_id!(
        auth_password_entry,
        AUTH_PASSWORD_ENTRY,
        "auth.credential.password"
    );
    define_focus_id!(auth_pin_entry, AUTH_PIN_ENTRY, "auth.credential.pin");
    define_focus_id!(
        auth_pin_setup_pin,
        AUTH_PIN_SETUP_PIN,
        "auth.pin_setup.pin"
    );
    define_focus_id!(
        auth_pin_setup_confirm_pin,
        AUTH_PIN_SETUP_CONFIRM_PIN,
        "auth.pin_setup.confirm_pin"
    );
    define_focus_id!(auth_first_run_pin, AUTH_FIRST_RUN_PIN, "auth.setup.pin");
    define_focus_id!(
        auth_first_run_confirm_pin,
        AUTH_FIRST_RUN_CONFIRM_PIN,
        "auth.setup.confirm_pin"
    );

    // Pre-auth login form fields
    define_focus_id!(auth_server_retry, AUTH_SERVER_RETRY, "auth.server.retry");
    define_focus_id!(
        auth_server_change,
        AUTH_SERVER_CHANGE,
        "auth.server.change"
    );
    define_focus_id!(
        auth_server_sign_out,
        AUTH_SERVER_SIGN_OUT,
        "auth.server.sign_out"
    );
    define_focus_id!(auth_server_quit, AUTH_SERVER_QUIT, "auth.server.quit");
    define_focus_id!(
        auth_server_address,
        AUTH_SERVER_ADDRESS,
        "auth.server.address"
    );
    define_focus_id!(
        auth_server_connect,
        AUTH_SERVER_CONNECT,
        "auth.server.connect"
    );
    define_focus_id!(
        auth_server_cancel,
        AUTH_SERVER_CANCEL,
        "auth.server.cancel"
    );

    define_focus_id!(
        auth_pre_auth_username,
        AUTH_PRE_AUTH_USERNAME,
        "auth.pre.username"
    );
    define_focus_id!(
        auth_pre_auth_password,
        AUTH_PRE_AUTH_PASSWORD,
        "auth.pre.password"
    );
}

use ids::{
    AUTH_FIRST_RUN_CONFIRM_PASSWORD, AUTH_FIRST_RUN_CONFIRM_PIN,
    AUTH_FIRST_RUN_DISPLAY_NAME, AUTH_FIRST_RUN_PASSWORD, AUTH_FIRST_RUN_PIN,
    AUTH_FIRST_RUN_SETUP_TOKEN, AUTH_FIRST_RUN_USERNAME, AUTH_PASSWORD_ENTRY,
    AUTH_PIN_ENTRY, AUTH_PIN_SETUP_CONFIRM_PIN, AUTH_PIN_SETUP_PIN,
    AUTH_PRE_AUTH_PASSWORD, AUTH_PRE_AUTH_USERNAME, AUTH_SERVER_ADDRESS,
    AUTH_SERVER_CANCEL, AUTH_SERVER_CHANGE, AUTH_SERVER_CONNECT,
    AUTH_SERVER_QUIT, AUTH_SERVER_RETRY, AUTH_SERVER_SIGN_OUT,
};

static AUTH_SERVER_RECOVERY_FIELDS: &[FocusId] = &[
    &AUTH_SERVER_RETRY,
    &AUTH_SERVER_SIGN_OUT,
    &AUTH_SERVER_CHANGE,
    &AUTH_SERVER_QUIT,
];

static AUTH_SERVER_EDITOR_FIELDS: &[FocusId] = &[
    &AUTH_SERVER_ADDRESS,
    &AUTH_SERVER_CONNECT,
    &AUTH_SERVER_CANCEL,
];

static AUTH_FIRST_RUN_FIELDS: &[FocusId] = &[
    &AUTH_FIRST_RUN_USERNAME,
    &AUTH_FIRST_RUN_DISPLAY_NAME,
    &AUTH_FIRST_RUN_PASSWORD,
    &AUTH_FIRST_RUN_CONFIRM_PASSWORD,
];

static AUTH_FIRST_RUN_CODE_FIELDS: &[FocusId] = &[&AUTH_FIRST_RUN_SETUP_TOKEN];

static AUTH_PASSWORD_ENTRY_FIELDS: &[FocusId] = &[&AUTH_PASSWORD_ENTRY];

static AUTH_PIN_ENTRY_FIELDS: &[FocusId] = &[&AUTH_PIN_ENTRY];

static AUTH_PIN_SETUP_FIELDS: &[FocusId] =
    &[&AUTH_PIN_SETUP_PIN, &AUTH_PIN_SETUP_CONFIRM_PIN];

static AUTH_FIRST_RUN_PIN_FIELDS: &[FocusId] =
    &[&AUTH_FIRST_RUN_PIN, &AUTH_FIRST_RUN_CONFIRM_PIN];

static AUTH_PRE_AUTH_FIELDS: &[FocusId] = &[
    &AUTH_PRE_AUTH_USERNAME,
    &AUTH_PRE_AUTH_PASSWORD,
    &AUTH_SERVER_CHANGE,
];

#[cfg(test)]
mod form_traversal_tests {
    use super::*;
    #[test]
    fn another_form_replaces_pending_probes_and_the_same_one_keeps_them() {
        let mut focus = FocusManager::default();
        let username = ids::auth_pre_auth_username();
        let first = focus.activate(FocusArea::AuthPreAuthLogin);
        assert_eq!(first, Some(username.clone()));
        let generation = focus.generation();
        assert_eq!(focus.activate(FocusArea::AuthPreAuthLogin), None);
        assert!(focus.is_generation(generation));
        assert_eq!(
            focus.resolve_traverse(false, Some(&username)),
            Some(ids::auth_pre_auth_password())
        );
        focus.activate(FocusArea::AuthPinSetup);
        assert!(!focus.is_generation(generation));
        assert!(!focus.active_field_ids().unwrap().contains(&username));
    }
}
