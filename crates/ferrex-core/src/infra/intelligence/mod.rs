//! Intelligence provider adapters.

mod openai_compatible;

pub use openai_compatible::{
    OpenAiCompatibleProvider, OpenAiCompatibleProviderConfig,
    is_local_discovery_endpoint,
};

pub(crate) use openai_compatible::bounded_chat_request_bytes;
