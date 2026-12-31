//! UI components module

pub(crate) mod metadata;
pub mod primitives;
pub mod search_dropdown;
mod search_input_scope;
pub(crate) use search_input_scope::result_id as search_result_id;
pub(crate) mod search_workspace;

pub use search_dropdown::{
    view_search_fullscreen, view_search_overlay, view_search_window,
};

pub(crate) mod preview_input_scope;
