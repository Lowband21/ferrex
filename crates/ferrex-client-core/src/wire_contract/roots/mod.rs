//! The roots the drift test covers: one per decoder entry point, each with
//! fixtures rendered from the server's types and the registries of the enums
//! its responses carry.
mod account;
mod administration;
mod browse;
mod catalog;
mod catalog_index;
mod channels;
mod collections;
mod discover;
mod editing;
mod errors;
pub(crate) mod home;
mod movie;
pub(crate) mod playback;
mod references;
mod scans;
mod search;
pub(crate) mod watch;

use super::{Enum, Root, Tagging};
use ferrex_api_types::types::{
    EpisodeID, MediaID, MovieID, SeasonID, SeriesID,
};
use uuid::Uuid;

// Register unit variants and force an explicit decision if the server adds one.
macro_rules! unit_enum {
    ($name:ident, $($variant:ident),+ $(,)?) => {{
        let variants = [$($name::$variant),+];
        for v in &variants {match v { $($name::$variant)|+ => {} }}
        super::Enum::new(stringify!($name),super::Tagging::Unit,variants)
    }};
}
pub(super) use unit_enum;

pub(crate) fn all() -> Vec<Root> {
    let mut roots = vec![
        catalog_index::root(),
        catalog_index::library_root(),
        catalog_index::capabilities_root(),
        errors::root(),
        references::root(),
        scans::root(),
        administration::libraries_root(),
        administration::security_root(),
        administration::root(),
        administration::roles_root(),
        administration::policy_root(),
        account::root(),
        account::permissions_root(),
        account::preferences_root(),
        channels::preview_root(),
        channels::series_root(),
        channels::root(),
        channels::directory_root(),
        channels::mode_root(),
        channels::forecast_root(),
        movie::root(),
        playback::root(),
        browse::root(),
        editing::capabilities_root(),
        editing::root(),
        collections::directory_root(),
        collections::members_root(),
        discover::root(),
        search::root(),
    ];
    roots.extend(catalog::roots());
    roots.extend(home::roots());
    roots.extend(watch::roots());
    roots
}

/// Every success envelope says `"status": "success"`.
const STATUS: (&str, &str) =
    ("$.status", "the success envelope's status is \"success\"");

/// `MediaID`, externally tagged: `{"Movie": "<uuid>"}`.
fn media_ids() -> Enum {
    let id = Uuid::from_u128(0x0123_4567_89ab_4def_8123_4567_89ab_cdef);
    let all = [
        MediaID::Movie(MovieID(id)),
        MediaID::Series(SeriesID(id)),
        MediaID::Season(SeasonID(id)),
        MediaID::Episode(EpisodeID(id)),
    ];
    for id in &all {
        match id {
            MediaID::Movie(_)
            | MediaID::Series(_)
            | MediaID::Season(_)
            | MediaID::Episode(_) => {}
        }
    }
    Enum::new("MediaID", Tagging::External, all)
}

/// A fixed, readable v4-shaped UUID.
fn id(n: u128) -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0000 | n)
}
