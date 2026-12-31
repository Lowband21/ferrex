//! Backend-neutral playback contracts.
//!
//! The embedded mpv adapter translates these commands and events without
//! exposing native types to player policy or UI code.

mod aac;
pub use aac::AacClock;
mod channel;
mod model;
mod policy;
mod reducer;
mod spectrum;

pub use channel::{
    BackendChannelError, DrainReport, PlaybackBackendEndpoint,
    PlaybackController, PlaybackControllerError, PlaybackEventSignal,
    playback_channel,
};
pub use model::*;
pub(crate) use policy::embedded_playback_unavailable;
pub use policy::{BackendRequest, default_in_process_mpv_target};
pub use reducer::{Reduction, reduce_event};
pub(crate) use spectrum::StereoAnalyzer;
pub use spectrum::{SPECTRUM_BUCKETS, StereoSpectrum};
