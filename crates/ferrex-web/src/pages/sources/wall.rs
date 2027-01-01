//! Titles as the libraries show them: a poster, a name, and a line about it.

use crate::{
    bench::Bench,
    controls::{picture, sign},
    web,
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::Message,
    origins::{Asked, Offer, Title},
};

/// A title on the page of a source.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    name: String,
    poster: Option<String>,
    is_series: bool,
    note: String,
    /// What shows it in the catalogue, if that is of any use here.
    asks: Option<Asked>,
}

impl Card {
    /// One of a library.
    pub fn of(one: &Title) -> Self {
        Self {
            name: one.title.clone(),
            poster: one.poster.clone(),
            is_series: one.series,
            note: one.year.map(|year| year.to_string()).unwrap_or_default(),
            asks: None,
        }
    }

    /// One that came from a source. Whoever presses it gets to see it in the
    /// catalogue.
    pub fn brought(one: &Title) -> Self {
        Self {
            asks: Some(Asked::like(one)),
            ..Self::of(one)
        }
    }

    /// One of a catalogue, which leads there.
    pub fn offered(one: &Offer) -> Self {
        Self {
            name: one.title.clone(),
            poster: one.cover.clone(),
            is_series: one.series,
            note: one.year.map(|year| year.to_string()).unwrap_or_default(),
            asks: Some(Asked::of(one)),
        }
    }

    /// Something else below its name than the year.
    pub fn note(self, note: String) -> Self {
        Self { note, ..self }
    }
}

/// Several beside each other. `look` says how many lines of them there are:
/// `once` or `twice` where more follows, `some` where they can have the whole
/// side of a wide page, and everything without it.
///
/// Those that lead somewhere are one stop for Tab together. The arrow keys
/// lead from one to the next, as far as they are to be seen.
#[component]
pub fn Wall(look: &'static str, cards: Vec<Card>) -> Element {
    let bench = use_context::<Bench>();
    let mut at = use_signal(|| 0_usize);
    let here = at().min(cards.len().saturating_sub(1));
    let cards = cards.into_iter().enumerate().map(|(place, card)| {
        let Card {
            name,
            poster,
            is_series,
            note,
            asks,
        } = card;
        let film = if is_series { "tv" } else { "film" };
        let inside = rsx! {
            span { class: "poster",
                if poster.is_some() {
                    {picture(poster.as_deref())}
                } else {
                    {sign(film)}
                }
            }
            b { "{name}" }
            span { class: "dim", "{note}" }
        };
        match asks {
            None => rsx! { div { key: "{place}", class: "card", {inside} } },
            Some(asked) => rsx! {
                button {
                    key: "{place}",
                    class: "card",
                    r#type: "button",
                    title: "{name}",
                    tabindex: if place == here { "0" } else { "-1" },
                    // Whoever presses one goes on from there.
                    onfocus: move |_| at.set(place),
                    onclick: move |_| {
                        bench.act(Message::Offers(asked.clone()));
                    },
                    {inside}
                }
            },
        }
    });
    rsx! {
        div {
            class: "posters {look}",
            onkeydown: move |event| {
                if let Some(to) = web::lead_around(&event, ".posters", here) {
                    at.set(to);
                }
            },
            {cards}
        }
    }
}
