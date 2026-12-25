//! The way from an empty server to the first film.

use crate::{
    ask::Method,
    console::Console,
    health::{Remedy, number},
    libraries::LIBRARIES,
    people::PEOPLE,
};

/// Something that a new server needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What it is about.
    pub title: &'static str,
    /// What it is good for, or how it went.
    pub words: String,
    /// Whether it is done.
    pub done: bool,
    /// What leads on from here.
    pub remedy: Option<Remedy>,
}

/// What a server without a library still needs, in the order that helps most.
/// One that has a library is past this, and only somebody who may add one can
/// get there.
pub fn steps(console: &Console) -> Option<[Step; 3]> {
    let may_add = |route| console.access.allows(Method::Post, route);
    if !console.libraries.as_ref()?.all.is_empty() || !may_add(LIBRARIES) {
        return None;
    }
    let mut needs = console.health.as_ref()?.needs.iter();
    let key = needs.find(|need| need.key.starts_with("metadata:"));
    let others = match may_add(PEOPLE) {
        true => "You have one. The page People adds those of others.",
        false => "You have one.",
    };
    let account = Step {
        title: "An account",
        words: others.into(),
        done: true,
        remedy: None,
    };
    let artwork = Step {
        title: "Titles and artwork",
        words: match key {
            Some(need) => need.detail.clone(),
            None => "Films and series get their titles, artwork and cast \
                     from TMDB."
                .into(),
        },
        done: key.is_none(),
        remedy: key.and_then(|need| need.remedy.clone()),
    };
    let library = Step {
        title: "Films and series",
        words: "Choose the folders they are in. Ferrex only reads the files \
                and never changes them."
            .into(),
        done: false,
        remedy: Some(Remedy::OpenLibrary { id: String::new() }),
    };
    Some([account, artwork, library])
}

/// `Two steps to the first film`.
pub fn title(steps: &[Step]) -> String {
    let left = steps.iter().filter(|step| !step.done).count();
    let steps = if left == 1 { "step" } else { "steps" };
    format!("{} {steps} to the first film", number(left))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        access::Access,
        health::{Health, Need, Weight},
        libraries::Libraries,
    };

    #[test]
    fn a_new_server_says_what_comes_next() {
        let need = Need {
            key: "metadata:missing".into(),
            weight: Weight::Attention,
            since: String::new(),
            title: "There is no key".into(),
            detail: "It is free.".into(),
            remedy: Some(Remedy::OpenSetting { key: "a.b".into() }),
        };
        let health = |needs| Health {
            version: "1".into(),
            started_at: String::new(),
            address: None,
            needs,
        };
        let mut console = Console::new(Access::all());
        assert_eq!(steps(&console), None, "nothing is known yet");
        console.libraries = Some(Libraries::default());
        console.health = Some(health(vec![need]));
        let all = steps(&console).unwrap();
        assert_eq!(title(&all), "Two steps to the first film");
        assert_eq!(all.map(|step| step.done), [true, false, false]);
        console.health = Some(health(Vec::new()));
        let all = steps(&console).unwrap();
        assert_eq!(title(&all), "One step to the first film");
    }
}
