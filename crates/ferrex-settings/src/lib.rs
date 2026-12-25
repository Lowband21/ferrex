//! Every setting of a Ferrex server, defined once.
//!
//! [`catalog`] holds the definitions. [`Settings`] puts the layers together:
//! what the console set, else what the system declares, else the default.
//! [`file`] and [`environment`] read those layers, [`change`] checks what
//! someone wants to change, and [`wire`] is what clients are told.

pub mod catalog;
pub mod change;
pub mod environment;
pub mod file;
mod kind;
pub mod reference;
mod settings;
mod value;
pub mod wire;

pub use catalog::{
    Applies, Fallback, Key, Level, OlderName, Place, Section, Setting,
};
pub use kind::{Choice, Item, Kind};
pub use settings::{Declared, Layer, Origin, Problem, Settings};
pub use value::{
    AUTOMATIC, Size, Typed, Value, read_size, read_time, write_size, write_time,
};
