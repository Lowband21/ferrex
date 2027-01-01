//! Square parts for the server console and the desktop app.
//!
//! Everything here speaks one language. Pictures of titles and people have
//! [round corners](picture::corner), everything else is square. Depth comes
//! from tones and shadows: what is cut into a surface is darker than it, what
//! lies above is lighter. Color means something:
//!
//! - **The first color** marks what is selected, where the keyboard is, and
//!   live data.
//! - **The second** marks the one leading action on a surface.
//! - **The third** says how much and how far: sliders, switches and progress.
//! - **Amber** needs attention.
//! - **Red** stops or deletes.
//!
//! People choose the first three, and all tones of the surfaces follow, see
//! [`use_palette`].
//!
//! None of them stands alone: a selection also has a line and a lighter tone,
//! a warning also has a sign and words.
//!
//! Components take a [`Kit`], which holds the text scale and these colors, and
//! are generic over the message type. They know nothing about the app. Every
//! control works by keyboard and shows where the keyboard is; [`focus`] has
//! the operations for Tab.
//!
//! # What is here
//!
//! | To show | Take |
//! | --- | --- |
//! | a page of sections, a list, the work and its details | [`workbench()`], [`rail()`], [`section()`] |
//! | panes that can be resized | [`split()`] with a [`Seam`], their sizes in [`Panes`] |
//! | a page that scrolls, with a ground down to the end of the window | [`reaching()`] |
//! | the bars that frame the work | [`header()`], [`cell()`], [`tabs()`], [`bar()`], [`foot()`], [`statement()`] |
//! | a button, several joined ones, or those of a dialog | [`action()`], [`actions()`], [`footer()`] |
//! | an input | [`field`], and [`pin()`] for a PIN |
//! | a choice | [`choice()`], [`segments()`], [`switch()`], [`toggle()`], [`chips()`] |
//! | an amount between two ends | [`slider()`] |
//! | the colors of the app | [`wheel()`], and [`sample()`] for a set of them |
//! | a row | [`ruled()`], [`entry()`], [`facts()`] |
//! | thousands of rows | [`table()`] |
//! | a setting, and changes that wait to be applied | [`setting()`], [`changes()`], [`above()`], [`code()`] |
//! | what needs attention, and that something worked | [`attention()`], [`done()`], [`toast()`] |
//! | nothing, not yet, no longer | [`empty()`], [`loading()`], [`failed()`] |
//! | measurements | [`instrument`] |
//! | pictures, and that one is chosen | [`artwork()`], [`backdrop()`], [`framed()`] |
//! | a sign on a picture | [`on_picture()`] |
//! | a question that has to be answered first | [`dialog()`] with [`over()`] |
//! | a form with nothing behind it, such as signing in | [`alone()`] |
//! | what can be done with something | [`menu()`] in a [`popup()`] |
//! | what a sign means | [`tip()`] |
//! | something else that can be pressed | [`press()`] on a [`surface()`] of your own |

mod mesh;
mod raise;

pub mod accent;
pub mod action;
pub mod arrange;
pub mod bar;
pub mod choice;
pub mod color;
pub mod credits;
pub mod dialog;
pub mod field;
pub mod focus;
pub mod instrument;
pub mod keyboard;
pub mod label;
pub mod menu;
pub mod modal_scope;
pub mod notice;
pub mod paint;
pub mod picture;
pub mod pin;
pub mod pinned;
pub mod press;
pub mod row;
pub mod sample;
pub mod scroll;
pub mod seam;
pub mod setting;
pub mod slider;
pub mod surface;
pub mod table;
pub mod tip;
pub mod tokens;
pub mod typeface;
pub mod wheel;
pub mod workbench;

pub use action::{action, actions, footer};
pub use arrange::{ends, joined, keyed, reaching};
pub use bar::{bar, cell, foot, header, statement, tabs};
pub use choice::{chips, choice, icon_toggle, segments, switch, toggle};
pub use dialog::{alone, dialog, over};
pub use label::{Elide, icon, label, prose, prose_height};
pub use lucide_icons::Icon;
pub use menu::{item, menu, popup};
pub use notice::{attention, done, empty, failed, loading, toast, with_toasts};
pub use picture::{artwork, backdrop, framed, on_picture};
pub use pin::pin;
pub use press::press;
pub use row::{entry, facts, ruled};
pub use sample::sample;
pub use scroll::scroll;
pub use seam::{Change, Panes, Seam, split};
pub use setting::{Source, above, changes, code, decision, setting};
pub use slider::slider;
pub use surface::{panel, rule, surface};
pub use table::table;
pub use tip::tip;
pub use tokens::{
    Ink, Kit, Shade, Type, height, palette, space, tone, use_palette, word,
};
pub use wheel::wheel;
pub use workbench::{Room, rail, section, workbench};

/// Names a component in debug output without the parts that cannot be shown.
macro_rules! opaque_debug {
    ($($name:ident),+ $(,)?) => {$(
        impl<Message> std::fmt::Debug for $name<'_, Message> {
            fn fmt(
                &self,
                f: &mut std::fmt::Formatter<'_>,
            ) -> std::fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    )+};
}
pub(crate) use opaque_debug;
