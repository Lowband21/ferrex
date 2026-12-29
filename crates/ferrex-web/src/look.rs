//! The colors of the page. Somebody chooses them in the desktop app, and they
//! belong to the account.

use crate::{bench::Bench, sign_in::State, web};
use dioxus::prelude::*;
use ferrex_api_types::api::routes::v1::users;
use ferrex_console::{
    ask::{Ask, Method, Request, read},
    browser::Person,
};
use ferrex_design::{
    look::Look,
    palette::{Palette, Rgb, Shade},
};
use serde::{Deserialize, Serialize};

/// Where this browser remembers them. The page has them from the start, and
/// after somebody has signed out.
const KEPT: &str = "look";

/// The colors of whoever was here last.
#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    person: String,
    look: Look,
}

/// What is needed of the answer.
#[derive(Debug, Deserialize)]
struct Account {
    /// Without it, the page has the usual look.
    chosen: Option<Look>,
}

/// Every color, under the name that it has in the style sheet.
pub fn colors(palette: &Palette) -> [(&'static str, Rgb); 29] {
    let mark = palette.mark();
    [
        ("well", palette.well),
        ("canvas", palette.canvas),
        ("track", palette.track),
        ("panel", palette.panel),
        ("raised", palette.raised),
        ("hover", palette.hover),
        ("selected", palette.selected),
        ("pressed", palette.pressed),
        ("seam", palette.seam),
        ("seam-strong", palette.seam_strong),
        ("warm", palette.warm),
        ("warm-raised", palette.warm_raised),
        ("warm-seam", palette.warm_seam),
        ("danger-seam", palette.danger_seam),
        ("text", palette.text),
        ("soft", palette.soft),
        ("dim", palette.dim),
        ("dim-lit", palette.dim_lit),
        ("mark", mark),
        ("strong", Shade::Strong.of(mark)),
        ("quiet", Shade::Quiet.of(mark)),
        ("deep", Shade::Deep.of(mark)),
        ("faint", Shade::Faint.of(mark)),
        ("live", palette.live()),
        ("lead", palette.second),
        ("amount", palette.amount()),
        ("attention", palette.attention),
        ("danger", palette.danger),
        ("good", palette.good),
    ]
}

/// Draws the page in the colors that it had the last time.
pub fn recall() {
    if let Some(kept) = kept() {
        show(&kept.look);
    }
}

/// Somebody has come. If somebody else was here last, the page has the usual
/// colors until the server answers.
pub fn welcome(person: &str) {
    let theirs = kept().filter(|kept| kept.person == person);
    show(&theirs.map(|kept| kept.look).unwrap_or_default());
}

fn kept() -> Option<Kept> {
    serde_json::from_str(&web::recall(KEPT)?).ok()
}

/// Draws the page in the colors of the account. Without an answer it stays as
/// it is.
pub async fn follow(bench: Bench) {
    let person = match &*bench.state.peek() {
        State::In(Person { name, .. }) => name.clone(),
        _ => return,
    };
    let request = Request {
        ask: Ask::Health,
        method: Method::Get,
        path: users::LOOK.into(),
        body: None,
    };
    let Some(answer) = bench.wait(web::ask(&request)).await else {
        return;
    };
    let Ok(Account { chosen }) = read(answer) else {
        return;
    };
    let look = chosen.unwrap_or_default();
    if let Ok(kept) = serde_json::to_string(&Kept { person, look }) {
        web::remember(KEPT, &kept);
    }
    show(&look);
}

fn show(look: &Look) {
    let palette = look.palette();
    for (name, color) in colors(&palette) {
        web::color(name, &color.to_string());
    }
    web::color_around(&palette.track.to_string());
}
