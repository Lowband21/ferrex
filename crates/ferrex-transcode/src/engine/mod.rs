//! Making streams for players that cannot take the original.
//!
//! A stream is HLS with fragmented MP4: one playlist for each picture quality
//! and each soundtrack. Its pieces are made when a player asks for them, by
//! one FFmpeg process for each track that runs on from there and waits when
//! it is far enough ahead.

mod command;
mod dolby;
mod fragments;
mod grid;
mod pieces;
mod playlist;
mod session;
mod silence;
mod text;
mod track;

#[cfg(test)]
mod tests;

pub(crate) use fragments::count_samples;
pub use grid::Grid;
pub(crate) use playlist::names;
pub use session::{Asset, Saved, Session, SessionError, Source};
pub use track::{Piece, TrackError};
