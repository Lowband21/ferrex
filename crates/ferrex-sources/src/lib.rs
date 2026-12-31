//! Titles that play from somewhere other than this server's own disks.
//!
//! Three things stay apart here, and everything else follows from it:
//!
//! - A **title** is a film or an episode. It belongs to the library, and so do
//!   its watch history and its place in lists.
//! - An **edition** is one cut of a title, with a timeline of its own. A
//!   position in one cut means nothing in another. See [`edition`].
//! - A **source** can play one edition: a file on this server, a file on a
//!   friend's server or a provider's stream. It can come and go without
//!   changing the title. See [`choice`].
//!
//! An **origin** is a system that has sources to offer. What it lists is an
//! [`offer::Offer`] and stays outside the library until an administrator takes
//! it in. [`provider::Provider`] is all that Ferrex needs to know about a new
//! kind of origin. [`xtream`] is the first one, and [`peer`] is a friend's
//! server.
//!
//! This crate stores nothing and knows no accounts of this server.

mod array;
pub mod choice;
pub mod edition;
pub mod error;
pub mod fence;
pub mod name;
pub mod offer;
pub mod peer;
pub mod provider;
pub mod secret;
pub mod shared;
pub mod slots;
pub mod xtream;

pub use error::SourceError;
pub use provider::Provider;
pub use secret::Secret;
