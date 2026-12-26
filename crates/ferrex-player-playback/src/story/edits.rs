//! Menus for private edits are shared by pointer and remote-control layouts.
use super::Action;
use ferrex_core::api::types::story::edit::{Binding, Saved, Scene};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum EditAction {
    Open,
    Select(Uuid),
    Play,
    Restart,
    Chapters,
    FromScene(usize),
    Delete,
    Confirm,
    Export,
    Import,
    Compose,
    BrowseCuts,
    LastReplay,
    Append(Uuid),
    Name(String),
    Start,
    End,
    Recent,
    Undo,
    Save,
    Link,
    Accept,
    Compare,
    Next,
    Previous,
    Cancel,
}

impl std::fmt::Debug for EditAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EditAction")
    }
}

#[derive(Default)]
pub struct Edits {
    pub open: bool,
    pub name: String,
    pub saved: Vec<Saved>,
    pub selected: Option<Uuid>,
    pub draft: Vec<Scene>,
    /// Source zero is always the open file. Other indices start at one.
    pub additional: Vec<Binding>,
    pub cuts: Option<Vec<Saved>>,
    pub marking: Option<u64>,
    pub composing: bool,
    pub removing: bool,
    pub review: Option<(usize, u64)>,
    pub other_cut: bool,
    pub adjustments: Vec<String>,
    pub review_index: usize,
    pub clock: Option<(u64, u64)>,
    /// Edit time and label for each occurrence in playback order.
    pub chapters: Vec<(u64, String)>,
    pub has_replay: bool,
}

impl std::fmt::Debug for Edits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edits")
            .field("open", &self.open)
            .finish_non_exhaustive()
    }
}

fn clock(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

impl Edits {
    pub fn selection(&self) -> Option<&Saved> {
        self.saved.iter().find(|s| Some(s.id) == self.selected)
    }

    pub fn start(&self, action: &EditAction) -> Option<u64> {
        let item = self.selection()?;
        let at = match action {
            EditAction::Play => item.position_ms,
            EditAction::Restart => 0,
            EditAction::FromScene(i) => self.chapters.get(*i)?.0,
            _ => return None,
        };
        (at < item.duration_ms).then_some(at)
    }

    pub fn description(&self) -> &'static str {
        if self.removing {
            "Delete this edit and its resume point from your account? The source videos are unchanged."
        } else if self.other_cut {
            "This cut is different. Compare both local copies to locate the same scenes. This can take several minutes."
        } else if !self.adjustments.is_empty() {
            "Review these proposed times before importing. Picture and sound agree. Your watched ranges won’t transfer."
        } else if self.review.is_some() {
            "All sources matched your files. Save the instructions to your account? Replays use only the scenes you’ve watched."
        } else if self.cuts.is_some() {
            "Add a copy of these scenes in their saved order. The old cut and its resume point stay unchanged."
        } else if self.composing {
            "Collect scenes in viewing order. A callback replays your earlier scenes when you reach the last one again."
        } else if !self.chapters.is_empty() {
            "Play the full edit from a scene. Times are in the edit. It may include unseen scenes."
        } else if self.selection().is_some_and(|s| s.duration_ms == 0) {
            "A callback pack. Use Show me why when you reach a linked scene."
        } else if self.selection().is_some() {
            "A full edit may include unseen scenes. It keeps its own place and never updates ordinary progress."
        } else {
            "Create a cut of this video or import instructions for files in your own library."
        }
    }

    pub(super) fn choices(&self) -> Vec<(Action, &'static str)> {
        use EditAction as E;
        let mut choices = Vec::new();
        if self.removing {
            return vec![
                (Action::Back, "Keep edit"),
                (Action::Edit(E::Confirm), "Delete edit"),
            ];
        }
        if self.other_cut {
            choices.push((Action::Edit(E::Compare), "Compare local cuts"));
        } else if self.review.is_some() {
            if self.review_index > 0 {
                choices.push((Action::Edit(E::Previous), "Previous scene"));
            }
            if self.review_index + 1 < self.adjustments.len() {
                choices.push((Action::Edit(E::Next), "Next scene"));
            } else {
                choices.push((Action::Edit(E::Accept), "Import edit"));
            }
        } else if let Some(cuts) = &self.cuts {
            choices.push((Action::Back, "Back to draft"));
            for cut in cuts {
                choices.push((Action::Edit(E::Append(cut.id)), "Add scenes"));
            }
            return choices;
        } else if self.composing {
            if self.marking.is_some() {
                choices.push((Action::Edit(E::End), "End scene here"));
                choices.push((Action::Edit(E::Cancel), "Discard start mark"));
            } else {
                choices.push((Action::Edit(E::Start), "Start scene here"));
                choices.push((Action::Edit(E::Recent), "Add last 12 seconds"));
                if self.has_replay {
                    choices
                        .push((Action::Edit(E::LastReplay), "Add last replay"));
                }
                choices.push((
                    Action::Edit(E::BrowseCuts),
                    "Add scenes from a saved cut…",
                ));
            }
            if !self.draft.is_empty() {
                choices.push((Action::Edit(E::Undo), "Undo last scene"));
            }
            if self.marking.is_none()
                && self.draft.iter().any(|scene| scene.source == 0)
            {
                choices.push((Action::Edit(E::Save), "Save cut"));
                if self.draft.len() >= 2
                    && self.draft.last().is_some_and(|s| s.source == 0)
                {
                    choices.push((Action::Edit(E::Link), "Save as callback"));
                }
            }
        } else if !self.chapters.is_empty() {
            choices.extend(
                (0..self.chapters.len()).map(|i| {
                    (Action::Edit(E::FromScene(i)), "Play from scene")
                }),
            );
        } else if let Some(item) = self.selection() {
            // Entry is on Back, so a second OK never starts an unseen scene.
            if item.duration_ms > 0 {
                if item.position_ms > 0 && item.position_ms < item.duration_ms {
                    choices.push((Action::Edit(E::Play), "Resume full edit"));
                }
                choices.push((
                    Action::Edit(E::Restart),
                    "Play full edit from start",
                ));
                choices.push((Action::Edit(E::Chapters), "Play from a scene…"));
            }
            choices.push((Action::Edit(E::Export), "Export instructions…"));
            choices.push((Action::Edit(E::Delete), "Delete edit…"));
        } else {
            for item in &self.saved {
                choices.push((Action::Edit(E::Select(item.id)), "Open edit"));
            }
            choices
                .push((Action::Edit(E::Compose), "Create a cut or callback"));
            choices.push((Action::Edit(E::Import), "Import instructions…"));
        }
        if self.other_cut || self.review.is_some() || self.selection().is_some()
        {
            choices.insert(0, (Action::Back, "Back"));
        } else {
            choices.push((Action::Back, "Back"));
        }
        choices
    }

    pub(super) fn label(&self, action: &EditAction, fallback: &str) -> String {
        use EditAction as E;
        match action {
            E::FromScene(i) => {
                if let Some((at, source)) = self.chapters.get(*i) {
                    return format!(
                        "Scene {}  ·  {}{source}",
                        i + 1,
                        clock(*at)
                    );
                }
            }
            E::Append(id) => {
                if let Some(item) = self
                    .cuts
                    .as_ref()
                    .and_then(|cuts| cuts.iter().find(|item| item.id == *id))
                {
                    return format!(
                        "{}  ·  {}",
                        item.name,
                        clock(item.duration_ms)
                    );
                }
            }
            E::Select(id) => {
                if let Some(item) = self.saved.iter().find(|s| s.id == *id) {
                    return if item.duration_ms > 0 {
                        format!("{}  ·  {}", item.name, clock(item.duration_ms))
                    } else {
                        format!("{}  ·  Callback", item.name)
                    };
                }
            }
            E::Play => {
                if let Some(item) = self.selection() {
                    return format!(
                        "{fallback} at {}",
                        clock(item.position_ms)
                    );
                }
            }
            E::End => {
                if let Some(at) = self.marking {
                    return format!("{fallback}  ·  From {}", clock(at));
                }
            }
            E::Save => {
                let duration = self
                    .draft
                    .iter()
                    .map(|s| s.end_ms.saturating_sub(s.start_ms))
                    .sum();
                let noun = if self.draft.len() == 1 {
                    "scene"
                } else {
                    "scenes"
                };
                return format!(
                    "{fallback}  ·  {} {noun}  ·  {}",
                    self.draft.len(),
                    clock(duration)
                );
            }
            E::Accept => {
                if let Some((count, duration)) = self.review {
                    return format!(
                        "{fallback}  ·  {count} scenes  ·  {}",
                        clock(duration)
                    );
                }
            }
            _ => {}
        }
        fallback.to_owned()
    }
}
