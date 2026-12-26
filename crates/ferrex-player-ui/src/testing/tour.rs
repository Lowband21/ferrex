//! Somebody goes through whole windows with nothing but the keyboard.

use super::stage::{
    Stage,
    walk::{Keyboard, Walk},
};
use crate::{
    common::{input_focus, messages::DomainMessage},
    domains::{
        settings::update::refresh_scaled_runtime, ui::windows::WindowKind,
    },
    state::State,
};
use iced::{Element, Size, window::Id};
use std::collections::HashSet;

/// The usual size of the text, and the largest one that all of the app is made
/// for, which is used in a small window.
const WINDOWS: [(f32, Size); 2] = [
    (1.0, Size::new(1440.0, 900.0)),
    (1.5, Size::new(1000.0, 700.0)),
];

/// All that the main window shows.
fn window(state: &State) -> Element<'_, DomainMessage> {
    let main = state.windows.get(WindowKind::Main);
    crate::view::view(state, main.unwrap_or_else(Id::unique))
}

pub(crate) struct Tour {
    stage: Stage,
    /// What does not have to be drawn again.
    drawn: HashSet<String>,
    wrong: Vec<String>,
}

impl Tour {
    pub(crate) fn new() -> Self {
        Self {
            stage: Stage::new(1440.0, 900.0),
            drawn: HashSet::new(),
            wrong: Vec::new(),
        }
    }

    /// Goes through the window as it is now, in both sizes. It has to show
    /// these words.
    pub(crate) fn visit(&mut self, state: &mut State, words: &str) {
        self.visit_only(state, words, window);
    }

    /// Goes through a part of the window. A question keeps the keyboard, while
    /// a pointer still gets to the header above it.
    pub(crate) fn visit_only(
        &mut self,
        state: &mut State,
        words: &str,
        view: fn(&State) -> Element<'_, DomainMessage>,
    ) {
        for (text, size) in WINDOWS {
            state.window_size = size;
            state.domains.ui.state.scaling_context.set_user_scale(text);
            refresh_scaled_runtime(state);
            // A switch also takes a press a little around itself, and each
            // control rounds on its own.
            let kit = state.domains.ui.state.size_provider.kit();
            let around = kit.px(6.0) + 1.0;
            let whole = input_focus::is_whole(state);
            let drawn = &mut self.drawn;
            self.stage.reset(size);
            let wrong = self.stage.with(view(state), |page, renderer, _| {
                let (missed, _) =
                    Keyboard::misses(page, renderer, size, around);
                let mut walk = Walk::new(page, renderer, size);
                if !missed.is_empty() {
                    let wrong = format!("only a pointer gets to {missed:?}");
                    walk.wrong.push(wrong);
                }
                if !walk.says(words) {
                    walk.wrong.push("it does not show".to_owned());
                }
                walk.through(drawn);
                // There the app lets Tab leave what is to be seen.
                if walk.asked && !whole {
                    walk.wrong.push("the app walks another way".to_owned());
                }
                walk.wrong
            });
            let wrong = wrong.into_iter();
            self.wrong
                .extend(wrong.map(|one| format!("{words}, {text}: {one}")));
        }
    }

    /// Nothing was in the way.
    pub(crate) fn end(self) {
        assert!(self.wrong.is_empty(), "{:#?}", self.wrong);
    }
}
