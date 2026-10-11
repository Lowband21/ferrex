//! Appearance owns staged pattern intent; the device-local hue is independent.
use crate::{
    common::messages::{DomainMessage, DomainUpdateResult},
    domains::ui::{
        settings_ui::SettingsUiMessage, shell_ui::UiShellMessage,
        types::ViewState,
    },
    infra::background::{
        DEFAULT_SEED, Pair, Source,
        store::{Commit, Hue, Preview, Publication},
        worker::{
            Event, Fence, MaterialRequest, PatternRequest, Target, Worker,
        },
    },
    state::State,
};
use ferrex_design::background::{MaterialRecipe, StructureRecipe};
use iced::{Subscription, Task};
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

pub const COLOR_ID: &str = "appearance-background-color";
pub const REGENERATE_ID: &str = "appearance-background-regenerate";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Generating,
    Coloring,
    Ready,
    GenerationError,
    Applying,
    ApplyError,
    Uncertain,
    Checking,
}
#[derive(Debug)]
pub struct Candidate {
    pub epoch: u64,
    pub recipe: StructureRecipe,
    pub source: Option<Arc<Source>>,
    pub pair: Option<Arc<Pair>>,
}
#[derive(Debug)]
pub struct Background {
    pub scope: Uuid,
    pub worker: Option<Worker>,
    pub loaded: bool,
    pub selection_revision: u64,
    pub structure: StructureRecipe,
    pub selected_source: Option<Arc<Source>>,
    pub selected: Arc<Pair>,
    pub hue: Hue,
    pub pattern_epoch: u64,
    pub candidate: Option<Candidate>,
    pub phase: Phase,
    pub editor: bool,
    pub error: Option<String>,
    pub color_error: Option<String>,
    pub commit: Option<Commit>,
}
impl Default for Background {
    fn default() -> Self {
        Self {
            scope: Uuid::new_v4(),
            worker: None,
            loaded: false,
            selection_revision: 0,
            structure: StructureRecipe::new(DEFAULT_SEED),
            selected_source: None,
            selected: Pair::default_encoded(),
            hue: Hue {
                schema: 1,
                revision: 0,
                turn: 0,
            },
            pattern_epoch: 0,
            candidate: None,
            phase: Phase::Idle,
            editor: false,
            error: None,
            color_error: None,
            commit: None,
        }
    }
}
impl Background {
    pub fn start(&mut self, root: PathBuf) {
        if self.worker.is_none() {
            self.worker = Some(Worker::start(root, self.scope));
        }
    }
    pub fn hue_degrees(&self) -> f32 {
        (190.0 + f32::from(self.hue.turn) * 360.0 / 65536.0) % 360.0
    }
    pub fn hue_name(&self) -> &'static str {
        match self.hue.turn {
            0 => "Blue",
            14564 => "Violet",
            27307 => "Rose",
            _ => "Custom",
        }
    }
    pub fn editable(&self) -> bool {
        self.loaded
            && self.selected_source.is_some()
            && self.structure.validate().is_ok()
            && self.selected.material.validate().is_ok()
    }
    pub fn can_use(&self) -> bool {
        self.commit.is_none()
            && self
                .candidate
                .as_ref()
                .and_then(|c| c.pair.as_ref())
                .is_some_and(|p| {
                    p.material == MaterialRecipe::new(self.hue.turn)
                })
            && self.phase == Phase::Ready
    }
    pub fn can_cancel(&self) -> bool {
        self.candidate.is_some()
            && (self.commit.is_none() || self.phase == Phase::ApplyError)
    }
    fn fence(&self, target: Target, recipe: &StructureRecipe) -> Fence {
        Fence {
            scope: self.scope,
            selection: self.selection_revision,
            pattern: if target == Target::Candidate {
                self.pattern_epoch
            } else {
                0
            },
            hue: self.hue.revision,
            structure: recipe.identity_sha256().unwrap_or_default(),
            material: MaterialRecipe::new(self.hue.turn)
                .identity_sha256()
                .unwrap(),
        }
    }
    fn matches(
        &self,
        target: Target,
        fence: &Fence,
        structure_only: bool,
    ) -> bool {
        let recipe = match target {
            Target::Selected => &self.structure,
            Target::Candidate => match &self.candidate {
                Some(c) => &c.recipe,
                None => return false,
            },
        };
        let current = self.fence(target, recipe);
        current.scope == fence.scope
            && current.selection == fence.selection
            && current.pattern == fence.pattern
            && current.structure == fence.structure
            && (structure_only
                || (current.hue == fence.hue
                    && current.material == fence.material))
    }
    fn recolor(&self, target: Target) {
        let (recipe, source) = match target {
            Target::Selected => {
                (&self.structure, self.selected_source.as_ref())
            }
            Target::Candidate => match &self.candidate {
                Some(c) => (&c.recipe, c.source.as_ref()),
                None => return,
            },
        };
        if let (Some(worker), Some(source)) = (&self.worker, source) {
            worker.material(MaterialRequest {
                target,
                fence: self.fence(target, recipe),
                source: source.clone(),
                material: MaterialRecipe::new(self.hue.turn),
            });
        }
    }
    fn discard(&mut self) {
        if self.commit.is_some() {
            if self.phase == Phase::ApplyError {
                self.commit = None;
            } else {
                return;
            }
        }
        self.pattern_epoch += 1;
        self.candidate = None;
        self.phase = Phase::Idle;
        self.error = None;
        if let Some(worker) = &self.worker {
            worker.cancel_candidate();
        }
    }
    fn generate(&mut self, seed: u32) {
        if !self.editable() || self.commit.is_some() {
            return;
        }
        self.pattern_epoch += 1;
        let recipe = StructureRecipe::new(seed);
        self.candidate = Some(Candidate {
            epoch: self.pattern_epoch,
            recipe: recipe.clone(),
            source: None,
            pair: None,
        });
        self.phase = Phase::Generating;
        self.error = None;
        if let Some(worker) = &self.worker {
            worker.pattern(PatternRequest {
                target: Target::Candidate,
                fence: self.fence(Target::Candidate, &recipe),
                recipe,
                expected: None,
            });
        }
    }
    fn event(&mut self, event: Event) {
        let acknowledge = event.scope() == self.scope
            && matches!(&event, Event::Source { .. } | Event::Material { .. });
        match event {
            Event::Restored {
                scope,
                selection,
                source,
                pair,
                hue,
                pending,
            } if scope == self.scope => {
                self.loaded = true;
                self.hue = hue;
                self.selected_source = source;
                if let Some(record) = selection {
                    self.selection_revision = record.revision;
                    self.structure = record.structure;
                }
                if let Some(pair) = pair {
                    self.selected = pair;
                }
                if let Some(commit) = pending {
                    self.pattern_epoch += 1;
                    self.candidate = Some(Candidate {
                        epoch: self.pattern_epoch,
                        recipe: commit.source.pixels.recipe().clone(),
                        source: Some(commit.source.clone()),
                        pair: Some(commit.pair.clone()),
                    });
                    self.commit = Some(commit);
                    self.phase = Phase::Uncertain;
                    if self
                        .candidate
                        .as_ref()
                        .and_then(|c| c.pair.as_ref())
                        .is_some_and(|p| {
                            p.material != MaterialRecipe::new(self.hue.turn)
                        })
                    {
                        self.recolor(Target::Candidate);
                    }
                }
                if self.structure.validate().is_err()
                    || self.selected.material.validate().is_err()
                {
                    self.color_error = Some("This saved background version can be displayed but cannot be recolored. Its files were preserved.".into());
                } else if self.selected.material
                    != MaterialRecipe::new(self.hue.turn)
                {
                    self.recolor(Target::Selected);
                }
            }
            Event::Source {
                target,
                fence,
                source,
            } if self.matches(target, &fence, true) => {
                match target {
                    Target::Selected => self.selected_source = Some(source),
                    Target::Candidate => {
                        self.candidate.as_mut().unwrap().source = Some(source);
                        self.phase = Phase::Coloring;
                    }
                }
                self.recolor(target);
            }
            Event::Material {
                target,
                fence,
                pair,
                cache_error,
            } if self.matches(target, &fence, false) => match target {
                Target::Selected => {
                    self.selected = pair;
                    if let Some(error) = cache_error {
                        self.color_error = Some(error);
                    }
                }
                Target::Candidate => {
                    self.candidate.as_mut().unwrap().pair = Some(pair);
                    if self.commit.is_none() {
                        self.phase = Phase::Ready;
                        self.error = None;
                    }
                }
            },
            Event::Failed {
                target,
                fence,
                error,
                structure_only,
            } if self.matches(target, &fence, structure_only) => match target {
                Target::Selected => self.color_error = Some(error),
                Target::Candidate => {
                    if self.commit.is_none() {
                        self.phase = Phase::GenerationError;
                        self.error = Some(error);
                    }
                }
            },
            Event::StartupFailed { scope, error } if scope == self.scope => {
                self.error = Some(error);
            }
            Event::HueSaved {
                scope,
                revision,
                error,
            } if scope == self.scope && revision == self.hue.revision => {
                self.color_error = error
            }
            Event::Published {
                scope,
                operation,
                outcome,
            } if scope == self.scope
                && self
                    .commit
                    .as_ref()
                    .is_some_and(|c| c.operation == operation) =>
            {
                match outcome {
                    Publication::Committed(record) => {
                        let commit = self.commit.take().unwrap();
                        self.structure = record.structure;
                        self.selection_revision = record.revision;
                        self.selected_source = Some(commit.source);
                        self.selected = self
                            .candidate
                            .as_ref()
                            .and_then(|c| c.pair.clone())
                            .filter(|p| {
                                p.material == MaterialRecipe::new(self.hue.turn)
                            })
                            .unwrap_or(commit.pair);
                        self.candidate = None;
                        self.phase = Phase::Idle;
                        self.error = None;
                        if let Some(worker) = &self.worker {
                            worker.cancel_candidate();
                        }
                        // Hue may have changed while Use was writing. It remains
                        // authoritative and recolors the newly selected pattern.
                        if self.selected.material
                            != MaterialRecipe::new(self.hue.turn)
                            || record.material
                                != MaterialRecipe::new(self.hue.turn)
                        {
                            self.recolor(Target::Selected);
                        }
                    }
                    Publication::NotPublished(error) => {
                        self.phase = Phase::ApplyError;
                        self.error = Some(error);
                    }
                    Publication::Uncertain(error) => {
                        self.phase = Phase::Uncertain;
                        self.error = Some(error);
                    }
                }
            }
            _ => {} // Stale worker results cannot replace either visible target.
        }
        if acknowledge {
            if let Some(worker) = &self.worker {
                worker.acknowledge();
            }
        }
    }
}
#[derive(Debug, Clone)]
pub enum Message {
    OpenColor,
    CloseColor,
    SetHue(u16),
    Regenerate,
    Cancel,
    Use,
    Retry,
    Escape,
    Left(Uuid),
    Worker(Event),
}
impl Message {
    pub fn ui(self) -> crate::domains::ui::messages::UiMessage {
        SettingsUiMessage::Background(self).into()
    }
}
pub fn on_appearance(state: &State) -> bool {
    !state.interface_mode.is_tenfoot()
        && matches!(state.domains.ui.state.view, ViewState::UserSettings)
        && state.domains.settings.current_section
            == crate::domains::settings::state::SettingsSection::Theme
}
pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    let visible = on_appearance(state);
    let mut task = Task::none();
    let background = &mut state.background;
    match message {
        Message::OpenColor if visible && background.editable() => {
            background.editor = true
        }
        Message::CloseColor => {
            background.editor = false;
            task = crate::common::input_focus::main(COLOR_ID);
        }
        Message::SetHue(turn) if visible && background.editable() => {
            if background.hue.turn != turn {
                background.hue.turn = turn;
                background.hue.revision += 1;
                background.color_error = None;
                if let Some(worker) = &background.worker {
                    worker.hue(background.hue);
                }
                background.recolor(Target::Selected);
                background.recolor(Target::Candidate);
                if background.candidate.is_some()
                    && background.commit.is_none()
                    && background.phase != Phase::Generating
                {
                    background.phase = Phase::Coloring;
                }
            }
        }
        Message::Regenerate if visible => background.generate(rand::random()),
        Message::Cancel if visible && background.can_cancel() => {
            background.discard();
            task = crate::common::input_focus::main(REGENERATE_ID);
        }
        Message::Use if visible && background.can_use() => {
            let candidate = background.candidate.as_ref().unwrap();
            let commit = Commit {
                operation: Uuid::new_v4(),
                expected_revision: background.selection_revision,
                source: candidate.source.as_ref().unwrap().clone(),
                pair: candidate.pair.as_ref().unwrap().clone(),
            };
            background.phase = Phase::Applying;
            background.error = None;
            background.commit = Some(commit.clone());
            if let Some(worker) = &background.worker {
                worker.commit(
                    commit,
                    Preview {
                        source: background
                            .selected_source
                            .as_ref()
                            .unwrap()
                            .clone(),
                        pair: background.selected.clone(),
                    },
                );
            }
        }
        Message::Retry
            if visible
                && matches!(
                    background.phase,
                    Phase::Uncertain
                        | Phase::ApplyError
                        | Phase::GenerationError
                ) =>
        {
            if let Some(commit) = &background.commit {
                background.phase = if background.phase == Phase::Uncertain {
                    Phase::Checking
                } else {
                    Phase::Applying
                };
                background.error = None;
                if let Some(worker) = &background.worker {
                    worker.commit(
                        commit.clone(),
                        Preview {
                            source: background
                                .selected_source
                                .as_ref()
                                .unwrap()
                                .clone(),
                            pair: background.selected.clone(),
                        },
                    );
                }
            } else if let Some(candidate) = &background.candidate {
                if let Ok(seed) = candidate.recipe.seed_value() {
                    background.generate(seed);
                }
            }
        }
        Message::Escape if visible => {
            if background.editor {
                background.editor = false;
                task = crate::common::input_focus::main(COLOR_ID);
            } else {
                background.discard();
                task = Task::done(DomainMessage::Ui(
                    UiShellMessage::NavigateBack.into(),
                ));
            }
        }
        Message::Left(scope) if scope == background.scope && !visible => {
            background.editor = false;
            background.discard();
        }
        Message::Worker(event) => background.event(event),
        _ => {}
    }
    DomainUpdateResult::task(task)
}
pub fn subscription(state: &State) -> Subscription<DomainMessage> {
    let mut subscriptions = vec![];
    if let Some(worker) = &state.background.worker {
        subscriptions.push(
            worker
                .subscription()
                .map(|event| DomainMessage::Ui(Message::Worker(event).ui())),
        );
    }
    if on_appearance(state) {
        subscriptions.push(iced::event::listen_with(
            |event, status, _window| {
                if status == iced::event::Status::Ignored
                    && matches!(
                        event,
                        iced::Event::Keyboard(
                            iced::keyboard::Event::KeyPressed {
                                key: iced::keyboard::Key::Named(
                                    iced::keyboard::key::Named::Escape
                                ),
                                ..
                            }
                        )
                    )
                {
                    Some(DomainMessage::Ui(Message::Escape.ui()))
                } else {
                    None
                }
            },
        ));
    } else if state.background.editor
        || (state.background.candidate.is_some()
            && state.background.commit.is_none())
    {
        subscriptions.push(Subscription::run_with(
            (state.background.scope, state.background.pattern_epoch),
            |(scope, _)| {
                futures::stream::once(std::future::ready(DomainMessage::Ui(
                    Message::Left(*scope).ui(),
                )))
            },
        ));
    }
    Subscription::batch(subscriptions)
}
#[cfg(test)]
mod tests;
