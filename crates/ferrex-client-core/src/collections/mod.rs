//! Versioned collection reads and edits. The host keeps exact prepared bytes
//! and owns all persistence, dispatch and recovery decisions.
pub mod authoring;
pub mod browse;
pub mod builder;
pub mod progress;
pub mod read;
pub mod write;
