//! Square parts for the server console and the desktop app.
//!
//! Everything here speaks one language. Corners are square. Depth comes from
//! tones and shadows: what is cut into a surface is darker than it, what lies
//! above is lighter. Color means something:
//!
//! - **Copper** marks the one leading action on a surface.
//! - **The user's accent** marks what is selected, where the keyboard is, and
//!   live data.
//! - **Amber** needs attention.
//! - **Red** stops or deletes.
//!
//! None of them stands alone: a selection also has a line and a lighter tone,
//! a warning also has a sign and words.
//!
//! Components take a [`Kit`], which holds the text scale and the accent, and
//! are generic over the message type. They know nothing about the app. Every
//! control works by keyboard and shows where the keyboard is; [`focus`] has
//! the operations for Tab.

mod raise;

pub mod accent;
pub mod action;
pub mod arrange;
pub mod bar;
pub mod choice;
pub mod color;
pub mod field;
pub mod focus;
pub mod keyboard;
pub mod label;
pub mod modal_scope;
pub mod paint;
pub mod pinned;
pub mod press;
pub mod scroll;
pub mod seam;
pub mod setting;
pub mod surface;
pub mod tip;
pub mod tokens;

pub use action::{action, actions, footer};
pub use arrange::{ends, joined, keyed};
pub use bar::{bar, cell, foot, header, statement, tabs};
pub use choice::{chips, choice, segments, switch};
pub use label::{Elide, icon, label, prose};
pub use lucide_icons::Icon;
pub use press::press;
pub use scroll::scroll;
pub use seam::{Change, Panes, Seam, split};
pub use setting::{Source, above, changes, code, decision, setting};
pub use surface::{panel, rule, surface};
pub use tip::tip;
pub use tokens::{Ink, Kit, Shade, Type, height, space, tone};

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
